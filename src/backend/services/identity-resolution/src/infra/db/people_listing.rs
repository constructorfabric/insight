use std::collections::BTreeMap;

use sea_orm::{ConnectionTrait as _, DatabaseConnection, DbBackend, QueryResult, Statement, Value};
use toolkit_security::SecurityContext;
use uuid::Uuid;

use super::tenant_scope::{NoTenant, Tenant, tenant_of};
use crate::config::VisibilityPolicy;

use super::sql_named::{BindError, bind_named, named_clauses, named_list};
use super::visible_set_sql::CURRENT_VISIBLE_SET_CTE;

const ORDER_KEY_CHARS: usize = 255;

const _: () = assert!(ORDER_KEY_CHARS * 4 < 1024);

#[derive(Debug, thiserror::Error)]
pub(crate) enum PeopleListingError {
    #[error("people listing query failed")]
    Database(#[from] sea_orm::DbErr),
    #[error("people listing row decoding failed: {0}")]
    RowDecode(String),
    #[error("people listing row contains an invalid person id")]
    InvalidPersonId(#[from] uuid::Error),
    #[error("people listing row contains invalid attributes")]
    InvalidAttributes(#[from] serde_json::Error),
    #[error("people listing query does not bind")]
    Bind(#[from] BindError),
    #[error(transparent)]
    NoTenant(#[from] NoTenant),
}

impl From<sea_orm::TryGetError> for PeopleListingError {
    fn from(error: sea_orm::TryGetError) -> Self {
        match error {
            sea_orm::TryGetError::DbErr(error) => Self::Database(error),
            sea_orm::TryGetError::Null(column) => Self::RowDecode(column),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Restrict<'a> {
    pub visible_to: Option<VisibleTo<'a>>,
}

impl Restrict<'_> {
    #[cfg(test)]
    const UNRESTRICTED: Self = Self { visible_to: None };
}

#[derive(Debug, Clone, Copy)]
pub struct VisibleTo<'a> {
    pub viewer_person_id: Uuid,
    pub org_source_type: &'a str,
    pub policy: VisibilityPolicy,
}

#[derive(Debug, Clone)]
pub struct PersonListRow {
    pub person_id: Uuid,
    pub email: Option<String>,
    pub username: Option<String>,
    pub display_name: Option<String>,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub attributes: BTreeMap<String, String>,
    pub manager_person_id: Option<Uuid>,
    pub manager_name: Option<String>,
    pub order_key: String,
}

#[derive(Debug, Clone, Copy)]
pub struct After<'a> {
    pub order_key: &'a str,
    pub person_id: Uuid,
}

#[derive(Debug, Clone, Copy)]
pub struct ListQuery<'a> {
    pub org_chart_source_type: &'a str,
    pub terms: &'a [String],
    pub person_ids: &'a [Uuid],
    pub any_of: &'a [Uuid],
    pub restrict: Restrict<'a>,
    pub after: Option<After<'a>>,
    pub limit: u64,
}

pub async fn list_persons(
    db: &DatabaseConnection,
    ctx: &SecurityContext,
    query: ListQuery<'_>,
) -> Result<Vec<PersonListRow>, PeopleListingError> {
    let tenant_id = tenant_of(ctx)?;
    let (sql, values) = build_query(tenant_id, query)?;
    let statement = Statement::from_sql_and_values(DbBackend::MySql, &sql, values);

    rows_from(db.query_all_raw(statement).await?)
}

#[derive(Debug)]
struct VisibleScopeSql {
    recursive: &'static str,
    cte: String,
    filter: &'static str,
    manager_gate: &'static str,
    params: Vec<(String, Value)>,
}

fn visible_scope(visible_to: Option<VisibleTo<'_>>) -> VisibleScopeSql {
    let Some(scope) = visible_to else {
        return VisibleScopeSql {
            recursive: "",
            cte: String::new(),
            filter: "",
            manager_gate: "",
            params: Vec::new(),
        };
    };

    VisibleScopeSql {
        recursive: "RECURSIVE ",
        cte: format!(",\n{CURRENT_VISIBLE_SET_CTE}"),
        filter: " AND EXISTS (SELECT 1 FROM visible_set vs WHERE vs.person_id = p.person_id)",
        manager_gate: " AND (p.person_id = @viewer_person_id OR EXISTS (\
             SELECT 1 FROM visible_set vs WHERE vs.person_id = p.manager_person_id\
             ))",
        params: vec![
            ("viewer_person_id".to_owned(), bytes(scope.viewer_person_id)),
            ("flat_tenant".to_owned(), scope.policy.is_flat().into()),
            ("org_source_type".to_owned(), scope.org_source_type.into()),
        ],
    }
}

fn build_query(tenant_id: Tenant, query: ListQuery<'_>) -> Result<(String, Vec<Value>), BindError> {
    let mut params = vec![
        ("tenant_id".to_owned(), tenant_id.into()),
        (
            "org_chart_source_type".to_owned(),
            query.org_chart_source_type.into(),
        ),
        ("limit".to_owned(), query.limit.into()),
    ];

    let scope = visible_scope(query.restrict.visible_to);
    let recursive = scope.recursive;
    let visible_cte = scope.cte;
    let manager_gate = scope.manager_gate;
    params.extend(scope.params);

    let (narrowing, narrowing_params) = narrowing_filters(query);
    let filters = format!("{}{narrowing}", scope.filter);
    params.extend(narrowing_params);

    let mut resume = "";
    if let Some(after) = query.after {
        resume = " WHERE (order_key > @after_key \
                  OR (order_key = @after_key AND person_id > @after_person_id))";
        params.push(("after_key".to_owned(), after.order_key.into()));
        params.push(("after_person_id".to_owned(), bytes(after.person_id)));
    }

    let sql = format!(
        r"
        WITH {recursive}ranked_managers AS (
            SELECT child_person_id,
                   parent_person_id,
                   ROW_NUMBER() OVER (
                       PARTITION BY child_person_id
                       ORDER BY insight_source_id
                   ) AS rn
            FROM org_chart
            WHERE insight_source_type = @org_chart_source_type
              AND insight_tenant_id = @tenant_id
              AND valid_to IS NULL
              AND parent_person_id IS NOT NULL
        ),
        presented_people AS (
            SELECT p.insight_tenant_id,
                   p.person_id,
                   p.email,
                   p.username,
                   p.attributes,
                   oc.parent_person_id AS manager_person_id,
                   COALESCE(
                       NULLIF(TRIM(p.display_name), ''),
                       NULLIF(TRIM(CONCAT_WS(' ',
                           NULLIF(TRIM(p.first_name), ''),
                           NULLIF(TRIM(p.last_name), '')
                       )), '')
                   ) AS display_name,
                   p.first_name,
                   p.last_name,
                   COALESCE(
                       NULLIF(TRIM(p.display_name), ''),
                       NULLIF(TRIM(CONCAT_WS(' ',
                           NULLIF(TRIM(p.first_name), ''),
                           NULLIF(TRIM(p.last_name), '')
                       )), ''),
                       NULLIF(TRIM(p.username), ''),
                       NULLIF(TRIM(p.email), '')
                   ) AS label
            FROM people p
            LEFT JOIN ranked_managers oc
              ON  oc.child_person_id = p.person_id
              AND oc.rn = 1
            WHERE p.insight_tenant_id = @tenant_id AND p.valid_to IS NULL
        ){visible_cte}
        SELECT person_id, email, username, display_name, first_name, last_name,
               attributes, manager_person_id, manager_name, order_key
        FROM (
            SELECT p.person_id,
                   p.email,
                   p.username,
                   p.display_name,
                   p.first_name,
                   p.last_name,
                   p.attributes,
                   manager.person_id AS manager_person_id,
                   manager.label AS manager_name,
                   CONCAT(
                       IF(p.label IS NULL, '1', '0'),
                       LEFT(LOWER(COALESCE(p.label, '')), {ORDER_KEY_CHARS})
                   ) AS order_key
            FROM presented_people p
            LEFT JOIN presented_people manager
              ON manager.person_id = p.manager_person_id{manager_gate}
            WHERE 1 = 1{filters}
        ) keyed{resume}
        ORDER BY order_key, person_id
        LIMIT @limit
    "
    );

    bind_named(&sql, &params)
}

fn narrowing_filters(query: ListQuery<'_>) -> (String, Vec<(String, Value)>) {
    let (named, named_params) = named_clauses(
        "person",
        query.person_ids.iter().copied().map(bytes),
        |name| format!(" AND p.person_id = @{name}"),
    );

    let (matched, matched_params) = named_clauses(
        "term",
        query.terms.iter().map(|term| like_pattern(term).into()),
        |name| {
            format!(
                " AND (CONCAT(' ', p.display_name) LIKE @{name} ESCAPE '!' \
                 OR CONCAT(' ', p.first_name) LIKE @{name} ESCAPE '!' \
                 OR CONCAT(' ', p.last_name) LIKE @{name} ESCAPE '!' \
                 OR CONCAT(' ', p.username) LIKE @{name} ESCAPE '!' \
                 OR CONCAT(' ', p.email) LIKE @{name} ESCAPE '!')"
            )
        },
    );

    let (any_of, any_of_params) = if query.any_of.is_empty() {
        (String::new(), Vec::new())
    } else {
        let (list, params) = named_list("any_of", query.any_of.iter().copied().map(bytes));
        (format!(" AND p.person_id IN ({list})"), params)
    };

    let mut params = named_params;
    params.extend(matched_params);
    params.extend(any_of_params);
    (format!("{named}{matched}{any_of}"), params)
}

fn bytes(id: Uuid) -> Value {
    id.as_bytes().to_vec().into()
}

fn like_pattern(term: &str) -> String {
    let escaped = term
        .replace('!', "!!")
        .replace('%', "!%")
        .replace('_', "!_");
    format!("% {escaped}%")
}

fn rows_from(rows: Vec<QueryResult>) -> Result<Vec<PersonListRow>, PeopleListingError> {
    rows.into_iter()
        .map(|row| {
            Ok(PersonListRow {
                person_id: Uuid::from_slice(&row.try_get::<Vec<u8>>("", "person_id")?)?,
                email: row.try_get("", "email")?,
                username: row.try_get("", "username")?,
                display_name: row.try_get("", "display_name")?,
                first_name: row.try_get("", "first_name")?,
                last_name: row.try_get("", "last_name")?,
                attributes: serde_json::from_str(&row.try_get::<String>("", "attributes")?)?,
                manager_person_id: row
                    .try_get::<Option<Vec<u8>>>("", "manager_person_id")?
                    .map(|value| Uuid::from_slice(&value))
                    .transpose()?,
                manager_name: row.try_get("", "manager_name")?,
                order_key: row.try_get("", "order_key")?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    type R = anyhow::Result<()>;

    fn query(
        terms: &[String],
        person_ids: &[Uuid],
        restrict: Restrict<'_>,
        after: Option<After<'_>>,
    ) -> Result<(String, Vec<Value>), BindError> {
        build_query(
            Tenant::for_test(Uuid::from_u128(1)),
            ListQuery {
                org_chart_source_type: "directory",
                terms,
                person_ids,
                any_of: &[],
                restrict,
                after,
                limit: 50,
            },
        )
    }

    #[test]
    fn browsing_orders_current_people_by_presented_label() -> R {
        let (sql, values) = query(&[], &[], Restrict::UNRESTRICTED, None)?;

        assert!(sql.contains("valid_to IS NULL"));
        assert!(sql.contains("SELECT p.insight_tenant_id,\n                   p.person_id"));
        assert!(sql.contains("manager_person_id"));
        assert!(sql.contains("ROW_NUMBER() OVER"));
        assert!(sql.contains("AND oc.rn = 1"));
        assert!(sql.contains("AND parent_person_id IS NOT NULL"));
        assert!(sql.contains("LEFT JOIN presented_people manager"));
        assert!(sql.contains("ORDER BY order_key, person_id"));
        assert!(sql.contains("NULLIF(TRIM(CONCAT_WS(' ',"));
        assert_eq!(sql.matches('?').count(), values.len());
        Ok(())
    }

    #[test]
    fn people_asked_for_by_id_widen_into_one_any_of_match() -> R {
        let any_of = [Uuid::from_u128(2), Uuid::from_u128(3), Uuid::from_u128(4)];
        let (sql, values) = build_query(
            Tenant::for_test(Uuid::from_u128(1)),
            ListQuery {
                org_chart_source_type: "directory",
                terms: &[],
                person_ids: &[],
                any_of: &any_of,
                restrict: Restrict::UNRESTRICTED,
                after: None,
                limit: 3,
            },
        )?;

        assert!(sql.contains("p.person_id IN (?, ?, ?)"), "{sql}");
        assert!(!sql.contains("p.person_id = ?"), "{sql}");
        assert_eq!(sql.matches('?').count(), values.len());
        Ok(())
    }

    #[test]
    fn every_term_and_named_person_narrows_the_page() -> R {
        let person_id = Uuid::from_u128(2);
        let terms = ["50%".to_owned(), "name_with_underscore".to_owned()];
        let (sql, values) = query(&terms, &[person_id], Restrict::UNRESTRICTED, None)?;

        assert!(sql.contains("p.person_id = ?"));
        assert_eq!(
            sql.matches("CONCAT(' ', p.display_name) LIKE ?").count(),
            terms.len()
        );
        assert_eq!(sql.matches('?').count(), values.len());
        assert!(values.contains(&Value::from("% 50!%%".to_owned())));
        assert!(values.contains(&Value::from("% name!_with!_underscore%".to_owned())));
        Ok(())
    }

    #[test]
    fn distinct_person_ids_are_separate_match_requirements() -> R {
        let person_ids = [Uuid::from_u128(2), Uuid::from_u128(3)];
        let (sql, values) = query(&[], &person_ids, Restrict::UNRESTRICTED, None)?;

        assert_eq!(sql.matches("p.person_id = ?").count(), person_ids.len());
        assert_eq!(sql.matches('?').count(), values.len());
        Ok(())
    }

    #[test]
    fn caller_visibility_and_resume_are_both_applied() -> R {
        let after = After {
            order_key: "0example person",
            person_id: Uuid::from_u128(4),
        };
        let restrict = Restrict {
            visible_to: Some(VisibleTo {
                viewer_person_id: Uuid::from_u128(3),
                org_source_type: "directory",
                policy: VisibilityPolicy::OrgChart,
            }),
        };
        let (sql, values) = query(&[], &[], restrict, Some(after))?;

        assert!(sql.contains("WITH RECURSIVE"));
        assert!(sql.contains("FROM visible_set vs"));
        assert!(sql.contains("LEFT JOIN presented_people manager"));
        assert!(sql.contains("order_key > ?"));
        assert_eq!(sql.matches('?').count(), values.len());
        Ok(())
    }

    #[test]
    fn the_own_row_exception_is_keyed_to_the_caller() -> R {
        let viewer = Uuid::from_u128(3);
        let restrict = Restrict {
            visible_to: Some(VisibleTo {
                viewer_person_id: viewer,
                org_source_type: "directory",
                policy: VisibilityPolicy::OrgChart,
            }),
        };

        let (sql, values) = query(&[], &[Uuid::from_u128(2)], restrict, None)?;

        let gate = sql.find("p.person_id = ? OR");
        let bound = gate.map(|at| &values[sql[..at].matches('?').count()]);
        assert_eq!(bound, Some(&Value::from(viewer.as_bytes().to_vec())));
        Ok(())
    }
}
