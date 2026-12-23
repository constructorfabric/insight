use std::ops::ControlFlow;

use sqlparser::ast::{Query, Statement, Visit as _, Visitor};
use sqlparser::dialect::ClickHouseDialect;
use sqlparser::tokenizer::{Token, Tokenizer};

use insight_clickhouse::scope::parse_read_statements;

const DENIED_TABLE_FUNCTIONS: &[&str] = &[
    "remote",
    "remotesecure",
    "cluster",
    "clusterallreplicas",
    "url",
    "urlcluster",
    "file",
    "filecluster",
    "s3",
    "s3cluster",
    "gcs",
    "hdfs",
    "hdfscluster",
    "azureblobstorage",
    "azureblobstoragecluster",
    "mysql",
    "postgresql",
    "jdbc",
    "odbc",
    "mongodb",
    "redis",
    "sqlite",
    "deltalake",
    "deltalakecluster",
    "hudi",
    "hudicluster",
    "iceberg",
    "icebergcluster",
    "executable",
    "merge",
    "dictionary",
];

pub fn validate_mcp_sql(sql: &str) -> Result<(), String> {
    let statements = parse_read_statements(sql)?;

    let query = match statements.as_slice() {
        [] => return Err("query is empty".to_owned()),
        [Statement::Query(query)] => query,
        [_] => return Err("query must be a single SELECT or WITH statement".to_owned()),
        _ => return Err("only one statement is allowed on the query path".to_owned()),
    };

    match query_output_control(query) {
        Some(QueryOutputControl::Settings) => {
            return Err("query-level SETTINGS are not allowed".to_owned());
        }
        Some(QueryOutputControl::Format) => {
            return Err("query-level FORMAT is not allowed".to_owned());
        }
        None => {}
    }
    if let Some(name) = first_denied_table_function(sql) {
        return Err(format!("table function `{name}` is not allowed"));
    }

    Ok(())
}

#[derive(Debug, Clone, Copy)]
enum QueryOutputControl {
    Settings,
    Format,
}

struct QueryOutputControlVisitor;

impl Visitor for QueryOutputControlVisitor {
    type Break = QueryOutputControl;

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<Self::Break> {
        if query.settings.is_some() {
            return ControlFlow::Break(QueryOutputControl::Settings);
        }
        if query.format_clause.is_some() {
            return ControlFlow::Break(QueryOutputControl::Format);
        }
        ControlFlow::Continue(())
    }
}

fn query_output_control(query: &Query) -> Option<QueryOutputControl> {
    match query.visit(&mut QueryOutputControlVisitor) {
        ControlFlow::Break(control) => Some(control),
        ControlFlow::Continue(()) => None,
    }
}

fn first_denied_table_function(sql: &str) -> Option<String> {
    let tokens = Tokenizer::new(&ClickHouseDialect {}, sql).tokenize().ok()?;

    let mut significant = tokens
        .iter()
        .filter(|token| !matches!(token, Token::Whitespace(_)));

    let mut previous: Option<&Token> = None;
    for token in significant.by_ref() {
        if !matches!(token, Token::LParen) {
            previous = Some(token);
            continue;
        }
        if let Some(Token::Word(word)) = previous {
            let lowered = word.value.to_ascii_lowercase();
            if DENIED_TABLE_FUNCTIONS.contains(&lowered.as_str()) {
                return Some(word.value.clone());
            }
        }
        previous = Some(token);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::validate_mcp_sql as mcp;

    #[test]
    fn mcp_gate_rejects_query_output_controls() {
        assert_eq!(
            mcp("SELECT * FROM system.one SETTINGS max_threads = 1"),
            Err("query-level SETTINGS are not allowed".to_owned())
        );
        assert_eq!(
            mcp("SELECT * FROM system.one FORMAT JSON"),
            Err("query-level FORMAT is not allowed".to_owned())
        );
    }

    #[test]
    fn mcp_gate_rejects_settings_in_nested_queries() {
        for sql in [
            "WITH rows AS (SELECT id FROM silver.events SETTINGS max_threads = 1) SELECT * FROM rows",
            "SELECT * FROM (SELECT id FROM silver.events SETTINGS max_threads = 1)",
        ] {
            assert_eq!(
                mcp(sql),
                Err("query-level SETTINGS are not allowed".to_owned()),
                "should reject: {sql}"
            );
        }
    }

    #[test]
    fn mcp_gate_rejects_external_functions_and_non_queries() {
        assert_eq!(
            mcp("SELECT * FROM file('/etc/passwd', CSV)"),
            Err("table function `file` is not allowed".to_owned())
        );
        assert!(mcp("DROP TABLE silver.events").is_err());
        assert!(mcp("SELECT 1; SELECT 2").is_err());
    }

    #[test]
    fn mcp_gate_rejects_external_table_functions() {
        for sql in [
            "SELECT * FROM remote('host:9000', db.t)",
            "SELECT * FROM url('http://x/y', CSV)",
            "SELECT * FROM s3('s3://bucket/key', CSV)",
            "SELECT * FROM mysql('h', 'db', 't', 'u', 'p')",
            "WITH x AS (SELECT * FROM cluster('c', system.one)) SELECT * FROM x",
            "SELECT * FROM MERGE(currentDatabase(), '.*')",
            "SELECT * FROM fileCluster('c', '/x', CSV)",
            "SELECT * FROM s3Cluster('c', 's3://b/k', CSV)",
            "SELECT * FROM azureBlobStorageCluster('c', 'conn', 'ct', 'b')",
            "SELECT * FROM icebergCluster('c', 's3://b/k')",
            "SELECT * FROM deltaLakeCluster('c', 's3://b/k')",
            "SELECT * FROM hudiCluster('c', 's3://b/k')",
        ] {
            assert!(mcp(sql).is_err(), "must reject external source: {sql:?}");
        }
        assert!(mcp("SELECT file FROM gold.events").is_ok());
    }

    #[test]
    fn mcp_gate_accepts_nested_read_queries() {
        for sql in [
            "SELECT name FROM system.tables LIMIT 5",
            "WITH rows AS (SELECT id FROM silver.events) SELECT * FROM rows",
            "SELECT * FROM (SELECT 1 AS value)",
        ] {
            assert!(mcp(sql).is_ok(), "should accept: {sql}");
        }
    }

    #[test]
    fn accepts_final_on_a_replacing_merge_tree_read() {
        for sql in [
            "SELECT a FROM silver.t FINAL",
            "SELECT a FROM silver.t AS r FINAL",
            "SELECT a FROM silver.t r FINAL WHERE a > 1",
            "SELECT a FROM silver.a AS x FINAL JOIN gold.b AS y FINAL USING (id)",
            "WITH d AS (SELECT a FROM silver.t AS r FINAL) SELECT * FROM d",
            "SELECT final FROM silver.t AS r FINAL",
            "SELECT a, final FROM silver.t AS r FINAL WHERE final > 1",
            "SELECT r.final FROM silver.t AS r FINAL GROUP BY final",
        ] {
            assert!(mcp(sql).is_ok(), "should accept FINAL read: {sql:?}");
        }
    }

    #[test]
    fn final_as_a_plain_identifier_still_parses() {
        assert!(mcp("SELECT final FROM gold.events").is_ok());
        assert!(mcp("SELECT `final` AS f FROM gold.events").is_ok());
    }

    #[test]
    fn final_does_not_relax_the_gate() {
        assert!(mcp("SELECT a FROM t AS r FINAL; DROP TABLE t").is_err());
        assert!(mcp("SELECT a FROM t AS r FINAL b").is_err());
        assert!(mcp("SELECT * FROM remote('h:9000', db.t) AS r FINAL").is_err());
    }

    #[test]
    fn accepts_read_queries() {
        for sql in [
            "SELECT 1",
            "select 1",
            "  SELECT * FROM t  ",
            "SELECT 1;",
            "SELECT count(*) FROM silver.events c JOIN person.map p ON c.id = p.id",
            "SELECT 1 UNION ALL SELECT 2",
            "WITH a AS (SELECT 1) SELECT * FROM a",
            "with a as (select 1) select * from a",
            "(SELECT 1)",
        ] {
            assert!(mcp(sql).is_ok(), "should accept: {sql:?}");
        }
    }

    #[test]
    fn accepts_comments_around_the_statement() {
        assert!(mcp("-- lead\nSELECT 1").is_ok());
        assert!(mcp("/* lead */ SELECT 1").is_ok());
        assert!(mcp("SELECT 1; -- trailing\n").is_ok());
        assert!(mcp("SELECT 1 /* trailing */").is_ok());
    }

    #[test]
    fn semicolons_and_keywords_inside_literals_are_inert() {
        assert!(mcp("SELECT ';' AS x").is_ok());
        assert!(mcp("SELECT 'a; DROP TABLE t' AS x FROM t").is_ok());
        assert!(mcp("SELECT 'it''s ok' AS x").is_ok());
    }

    #[test]
    fn rejects_empty() {
        for sql in ["", "   ", "\n\t ", "-- only a comment\n", "/* nothing */"] {
            assert!(mcp(sql).is_err(), "should reject empty: {sql:?}");
        }
    }

    #[test]
    fn rejects_non_read_statements() {
        for sql in [
            "INSERT INTO t VALUES (1)",
            "DROP TABLE t",
            "DELETE FROM t",
            "TRUNCATE TABLE t",
            "ALTER TABLE t ADD COLUMN c Int",
            "CREATE TABLE t (x Int)",
            "SET max_threads = 1",
            "SELECTX 1",
        ] {
            assert!(mcp(sql).is_err(), "should reject: {sql:?}");
        }
    }

    #[test]
    fn rejects_multiple_statements() {
        for sql in [
            "SELECT 1; SELECT 2",
            "SELECT 1; DROP TABLE t",
            "SELECT 1 ; INSERT INTO t VALUES (1)",
            "SELECT 'it''s'; SELECT 2",
        ] {
            assert!(mcp(sql).is_err(), "should reject multi-statement: {sql:?}");
        }
    }
}
