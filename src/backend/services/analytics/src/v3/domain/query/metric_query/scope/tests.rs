use serde_json::{Value, json};
use uuid::Uuid;

use super::*;
use crate::v3::domain::kinds::dataset::declaration::Declaration;
use crate::v3::domain::query::metric_query::over::Over;
use crate::v3::domain::query::metric_query::{MetricQuery, TableEngine};
use crate::v3::domain::query::time_window::Window;

const TENANT_A: u128 = 0x0000_0000_0000_4000_8000_0000_0000_000a;
const TENANT_B: u128 = 0x0000_0000_0000_4000_8000_0000_0000_000b;

fn tenant(id: u128) -> TenantId {
    TenantId::new(Uuid::from_u128(id)).unwrap_or_else(|| panic!("a seeded tenant is not nil"))
}

fn metric(body: Value) -> MetricQuery {
    serde_json::from_value(body)
        .unwrap_or_else(|error| panic!("the fixture metric parses: {error}"))
}

fn by_author(handle: &str) -> MetricQuery {
    metric(json!({
        "table": "insight.git_metric_observations",
        "fields": [
            { "column": "author", "type": "string", "as_name": "author", "person": handle },
            { "agg": "count", "column": "commit_id", "type": "int", "as_name": "commits" }
        ],
        "group_by": ["author"],
        "filters": [{ "column": "measure_key", "type": "string", "op": "eq", "value": "commits" }]
    }))
}

fn declaration(row_identity: &[&str]) -> Declaration {
    serde_json::from_value(json!({
        "title": "Commits",
        "fields": [
            { "name": "day", "path": "day", "type": "datetime", "default_clock": true },
            { "name": "lines", "path": "lines", "type": "int" },
            { "name": "author", "path": "author", "type": "string", "person": "email" }
        ],
        "row_identity": row_identity
    }))
    .unwrap_or_else(|error| panic!("the fixture declaration parses: {error}"))
}

fn lines_per_author() -> MetricQuery {
    metric(json!({
        "dataset": "commits",
        "fields": [
            { "field": "author", "type": "string", "as_name": "author" },
            { "field": "lines", "type": "int", "agg": "sum", "as_name": "lines" }
        ],
        "group_by": ["author"]
    }))
}

fn compiled_reads(scope: &QueryScope) -> Vec<(&'static str, String)> {
    let replacing = by_author("email")
        .compile_window(
            scope,
            &Window::legacy(),
            TableEngine::ReplacingMergeTree,
            None,
        )
        .unwrap_or_else(|error| panic!("the replacing read compiles: {error}"));
    let undated = metric(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "fields": [{ "agg": "count", "type": "int", "as_name": "events" }]
    }))
    .undated_query(TableEngine::MergeTree, None, scope)
    .unwrap_or_else(|error| panic!("the undated count compiles: {error}"))
    .unwrap_or_else(|| panic!("a clocked metric has an undated count"));

    let mut reads = vec![
        ("email person", by_author("email").compile(scope)),
        ("id person", by_author("id").compile(scope)),
    ]
    .into_iter()
    .map(|(case, compiled)| {
        let compiled = compiled.unwrap_or_else(|error| panic!("{case} compiles: {error}"));
        (case, compiled.sql)
    })
    .collect::<Vec<_>>();
    reads.push(("final read", replacing.sql));
    reads.push(("undated count", undated.sql));

    for (case, row_identity) in [
        ("dataset", &[][..]),
        ("deduplicated dataset", &["author"][..]),
    ] {
        let declared = declaration(row_identity);
        let over = Over {
            declaration: &declared,
            database: "insight_datasets",
            table: "ds_commits_1",
        };
        let sql = lines_per_author()
            .compile_over(scope, &Window::legacy(), over)
            .unwrap_or_else(|error| panic!("{case} compiles: {error}"))
            .sql;
        reads.push((case, sql));
    }

    reads
}

fn relations_read(sql: &str) -> Vec<(usize, &str)> {
    sql.match_indices("FROM `").collect()
}

#[test]
fn every_relation_a_metric_reads_keeps_to_the_rows_of_its_tenant() {
    let scope = QueryScope::of_tenant(tenant(TENANT_A));
    let predicate = format!("WHERE `insight_tenant_id` = '{}'", tenant(TENANT_A));

    for (case, sql) in compiled_reads(&scope) {
        let reads = relations_read(&sql);
        assert!(!reads.is_empty(), "{case} reads a relation: {sql}");

        for (at, _) in reads {
            let relation = &sql[at..];
            let named = relation
                .find(" WHERE ")
                .map_or(relation, |end| &relation[..end]);
            assert!(
                relation[named.len()..].starts_with(&format!(" {predicate}")),
                "{case}: `{named}` is not cut to the tenant: {sql}"
            );
            assert!(
                !named.contains('(') && !named.contains(" JOIN "),
                "{case}: `{named}` reads more than one relation before its tenant: {sql}"
            );
        }
    }
}

#[test]
fn the_same_metric_compiled_for_two_tenants_names_only_its_own() {
    let for_a = compiled_reads(&QueryScope::of_tenant(tenant(TENANT_A)));
    let for_b = compiled_reads(&QueryScope::of_tenant(tenant(TENANT_B)));

    for ((case, sql_a), (_, sql_b)) in for_a.iter().zip(&for_b) {
        assert!(
            sql_a.contains(&tenant(TENANT_A).to_string()),
            "{case}: {sql_a}"
        );
        assert!(
            !sql_a.contains(&tenant(TENANT_B).to_string()),
            "{case}: {sql_a}"
        );
        assert!(
            !sql_b.contains(&tenant(TENANT_A).to_string()),
            "{case}: {sql_b}"
        );
        assert_eq!(
            sql_a.replace(&tenant(TENANT_A).to_string(), "<tenant>"),
            sql_b.replace(&tenant(TENANT_B).to_string(), "<tenant>"),
            "{case}: the two reads differ only by the tenant"
        );
    }
}

#[test]
fn the_persons_a_metric_joins_are_the_persons_of_its_tenant() {
    let scope = QueryScope::of_tenant(tenant(TENANT_A));
    let predicate = format!("`insight_tenant_id` = '{}'", tenant(TENANT_A));

    for handle in ["email", "id"] {
        let sql = by_author(handle)
            .compile(&scope)
            .unwrap_or_else(|error| panic!("the {handle} join compiles: {error}"))
            .sql;
        let persons_read = sql.matches("FROM `identity`.`identity_persons`").count();
        let persons_cut = sql
            .matches(&format!(
                "FROM `identity`.`identity_persons` WHERE {predicate}"
            ))
            .count();

        assert_eq!(
            persons_read, 2,
            "the name and the {handle} read persons: {sql}"
        );
        assert_eq!(persons_cut, persons_read, "{handle}: {sql}");
    }
}

#[test]
fn every_read_the_compiler_builds_is_one_the_scoped_client_accepts() {
    for (case, sql) in compiled_reads(&QueryScope::of_tenant(tenant(TENANT_A))) {
        assert!(
            insight_clickhouse::check_scoped_read(&sql).is_ok(),
            "{case} is refused by the scoped client: {sql}"
        );
    }
}

#[test]
fn a_metric_reads_no_bronze_staging_or_system_database() {
    let scope = QueryScope::of_tenant(tenant(TENANT_A));
    let cases = [
        (json!({ "table": "git_metric_observations" }), true),
        (json!({ "table": "insight.git_metric_observations" }), true),
        (
            json!({ "database": "insight", "table": "git_metric_observations" }),
            true,
        ),
        (json!({ "table": "silver.class_git_commits" }), true),
        (json!({ "table": "staging.git_commits" }), false),
        (
            json!({ "database": "Staging", "table": "git_commits" }),
            false,
        ),
        (json!({ "table": "identity.identity_persons" }), true),
        (json!({ "table": "bronze_github.commits" }), false),
        (
            json!({ "database": "bronze_github", "table": "commits" }),
            false,
        ),
        (json!({ "table": "Bronze_Github.commits" }), false),
        (json!({ "table": "insight_datasets.ds_commits_1" }), false),
        (json!({ "table": "system.tables" }), false),
        (
            json!({ "database": "INFORMATION_SCHEMA", "table": "tables" }),
            false,
        ),
        (json!({ "table": "information_schema.columns" }), false),
    ];

    for (relation, admitted) in cases {
        let mut body = relation.clone();
        body["fields"] = json!([{ "agg": "count", "type": "int", "as_name": "rows" }]);
        let written = metric(body);

        let checked = written.check_table(&scope);
        let compiled = written.compile(&scope);

        if admitted {
            assert!(checked.is_ok(), "should admit {relation}: {checked:?}");
            assert!(compiled.is_ok(), "should compile {relation}: {compiled:?}");
        } else {
            assert!(
                matches!(checked, Err(MetricQueryError::OutsideScope(_))),
                "should refuse {relation}: {checked:?}"
            );
            assert!(
                matches!(compiled, Err(MetricQueryError::OutsideScope(_))),
                "should refuse to compile {relation}: {:?}",
                compiled.map(|compiled| compiled.sql)
            );
        }
    }
}
