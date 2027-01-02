use std::collections::BTreeSet;
use std::ops::ControlFlow;

use sqlparser::ast::{
    Expr, InTarget, ObjectName, Query, Statement, TableFactor, Visit as _, Visitor,
};

use super::parse::parse_read_statements;

// Table functions that generate rows instead of reading stored ones, so there
// is no tenant to bind them to.
const GENERATING_TABLE_FUNCTIONS: &[&str] = &["numbers", "zeros", "values", "generate_series"];

// Scalar functions that read a dictionary or a Join table past the per-table
// tenant filter (`dictGet*`, `dictHas`, `joinGet*`, ...).
const STORED_DATA_FUNCTION_PREFIXES: &[&str] = &["dict", "joinget"];

// The function form of `IN`, whose right side may name a table the parser
// sees as a plain identifier.
const IN_FUNCTIONS: &[&str] = &[
    "in",
    "notin",
    "nullin",
    "notnullin",
    "globalin",
    "globalnotin",
    "globalnullin",
    "globalnotnullin",
];

// SAFETY: an inline SETTINGS clause overrides the request's settings for the
// reads under it, `additional_table_filters` among them. Only resource limits
// and join semantics pass: they cannot widen the rows a read returns. The
// `asterisk_include_*` pair only adds the computed columns of those rows to `*`.
const INLINE_SETTINGS: &[&str] = &[
    "asterisk_include_alias_columns",
    "asterisk_include_materialized_columns",
    "join_use_nulls",
    "max_bytes_to_read",
    "max_execution_time",
    "max_memory_usage",
    "max_result_bytes",
    "max_result_rows",
    "max_rows_to_read",
    "max_threads",
    "result_overflow_mode",
    "timeout_overflow_mode",
];

/// A stored relation a statement reads: `database.table`, or a bare `table`
/// of the connection's database.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Relation {
    pub(crate) database: Option<String>,
    pub(crate) table: String,
}

/// Every relation `sql` names in a FROM or JOIN, in CTEs and subqueries too.
/// A CTE name is listed as well: a filter keyed on a table that does not
/// exist binds nothing. Refuses what a per-table filter cannot bind.
pub(crate) fn relations_read(sql: &str) -> Result<BTreeSet<Relation>, String> {
    let statements = parse_read_statements(sql)?;
    let query = match statements.as_slice() {
        [Statement::Query(query)] => query,
        [] => return Err("query is empty".to_owned()),
        [_] => return Err("query must be a single SELECT or WITH statement".to_owned()),
        _ => return Err("only one statement is allowed".to_owned()),
    };

    let mut visitor = TenantBoundReads::default();
    if let ControlFlow::Break(reason) = query.visit(&mut visitor) {
        return Err(reason);
    }

    Ok(visitor.relations)
}

#[derive(Default)]
struct TenantBoundReads {
    relations: BTreeSet<Relation>,
}

impl Visitor for TenantBoundReads {
    type Break = String;

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<Self::Break> {
        if let Some(settings) = &query.settings
            && let Some(setting) = settings
                .iter()
                .find(|setting| !INLINE_SETTINGS.contains(&setting.key.value.as_str()))
        {
            return ControlFlow::Break(format!("inline setting `{}` is not allowed", setting.key));
        }
        if query.format_clause.is_some() {
            return ControlFlow::Break("FORMAT is not allowed".to_owned());
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, table_factor: &TableFactor) -> ControlFlow<Self::Break> {
        match table_factor {
            TableFactor::Table {
                name, args: None, ..
            } => match relation(name) {
                Some(relation) => {
                    self.relations.insert(relation);
                    ControlFlow::Continue(())
                }
                None => ControlFlow::Break(format!(
                    "table `{name}` must be a plain `database.table` name"
                )),
            },
            TableFactor::Table { name, .. } => {
                let lowered = name.to_string().to_ascii_lowercase();
                if GENERATING_TABLE_FUNCTIONS.contains(&lowered.as_str()) {
                    return ControlFlow::Continue(());
                }
                ControlFlow::Break(format!("table function `{name}` is not allowed"))
            }
            TableFactor::Derived { .. } | TableFactor::NestedJoin { .. } => {
                ControlFlow::Continue(())
            }
            other => ControlFlow::Break(format!("`{other}` is not allowed")),
        }
    }

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<Self::Break> {
        match expr {
            Expr::Function(function) => {
                let lowered = unquoted_name(&function.name).to_ascii_lowercase();
                if IN_FUNCTIONS.contains(&lowered.as_str())
                    || STORED_DATA_FUNCTION_PREFIXES
                        .iter()
                        .any(|prefix| lowered.starts_with(prefix))
                {
                    return ControlFlow::Break(format!(
                        "function `{}` is not allowed",
                        function.name
                    ));
                }
            }
            // ClickHouse reads `x IN t`, `x IN (t)` and `x IN ((t))` as a set
            // built from table `t`.
            Expr::In {
                target: InTarget::List(list),
                ..
            } if matches!(list.as_slice(), [only] if names_a_table(only)) => {
                return ControlFlow::Break(
                    "`IN` over a table name is not allowed; use `IN (SELECT ...)`".to_owned(),
                );
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }
}

fn names_a_table(expr: &Expr) -> bool {
    match expr {
        Expr::Identifier(_) | Expr::CompoundIdentifier(_) => true,
        Expr::Nested(inner) => names_a_table(inner),
        _ => false,
    }
}

/// The last part of `name` as ClickHouse resolves it: `` `in` `` is `in`.
fn unquoted_name(name: &ObjectName) -> String {
    name.0
        .last()
        .and_then(|part| part.as_ident())
        .map_or_else(|| name.to_string(), |ident| ident.value.clone())
}

fn relation(name: &ObjectName) -> Option<Relation> {
    let parts = name
        .0
        .iter()
        .map(|part| part.as_ident().map(|ident| ident.value.as_str()))
        .collect::<Option<Vec<_>>>()?;
    let plain = |part: &&str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    };
    if !parts.iter().all(plain) {
        return None;
    }

    match parts.as_slice() {
        [table] => Some(Relation {
            database: None,
            table: (*table).to_owned(),
        }),
        [database, table] => Some(Relation {
            database: Some((*database).to_owned()),
            table: (*table).to_owned(),
        }),
        _ => None,
    }
}
