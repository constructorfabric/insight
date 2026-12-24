use serde_json::{Value, json};

use super::*;
use crate::v3::domain::kinds::metric::answerable::EffectiveClock;
use crate::v3::domain::query::metric_query::{
    CompiledQuery, Currency, FieldType, MetricQuery, QueryScope, TableEngine, Unit,
};
use crate::v3::domain::query::time_window::{RequestedRange, Window};

fn composite(body: Value) -> Composite {
    serde_json::from_value(body).unwrap_or_else(|error| panic!("the composite parses: {error}"))
}

fn query(body: Value) -> MetricQuery {
    serde_json::from_value(body).unwrap_or_else(|error| panic!("the child parses: {error}"))
}

fn per_team(table: &str, extra_fields: &[Value], filters: &[Value]) -> MetricQuery {
    let mut fields = vec![json!({ "column": "team", "type": "string", "as_name": "team" })];
    fields.extend(extra_fields.iter().cloned());

    query(json!({
        "table": table,
        "time": { "column": "occurred_at" },
        "fields": fields,
        "group_by": ["team"],
        "filters": filters
    }))
}

fn counted() -> Value {
    json!({ "agg": "count", "type": "int", "as_name": "count" })
}

fn incidents_per_deploy() -> Composite {
    composite(json!({
        "combine": { "incidents": "incident-counts", "deploys": "deploy-counts" },
        "group_by": ["team"],
        "fields": [
            { "as_name": "incidents", "field": "incidents.count" },
            { "as_name": "deploys", "field": "deploys.count" },
            { "as_name": "incidents_per_deploy", "divide": ["incidents", "deploys"] }
        ],
        "order_by": { "field": "incidents_per_deploy", "direction": "desc" },
        "limit": 50
    }))
}

fn last_week(bucketed: bool) -> Window {
    let now = chrono::DateTime::parse_from_rfc3339("2026-09-10T15:00:00Z")
        .unwrap_or_else(|error| panic!("the synthetic clock parses: {error}"))
        .to_utc();
    let resolved = RequestedRange::parse("P7D")
        .and_then(|range| range.resolve(now))
        .unwrap_or_else(|error| panic!("the range resolves: {error}"));

    if bucketed {
        resolved
    } else {
        resolved.unbucketed()
    }
}

fn paired<'a>(
    composite: &'a Composite,
    children: &'a [(&str, MetricQuery)],
) -> Vec<(&'a Alias, &'a MetricQuery)> {
    composite
        .combine()
        .iter()
        .map(|combined| {
            let Some((_, child)) = children
                .iter()
                .find(|(alias, _)| *alias == combined.alias.as_str())
            else {
                panic!("the case gives `{}` a child", combined.alias.as_str());
            };
            (&combined.alias, child)
        })
        .collect()
}

fn admitted(
    composite: &Composite,
    children: &[(&str, MetricQuery)],
) -> Result<Admitted, CompositeError> {
    let candidates: Vec<Candidate<'_>> = paired(composite, children)
        .into_iter()
        .map(|(alias, child)| Candidate {
            alias,
            query: child,
            kinds: child.column_kinds(None, false),
            dated: EffectiveClock::of_table(child).is_some(),
        })
        .collect();

    composite.admit(&candidates)
}

fn compiled(
    composite: &Composite,
    children: &[(&str, MetricQuery)],
    window: &Window,
) -> CompiledQuery {
    compile(composite, children, window)
        .unwrap_or_else(|error| panic!("the composite compiles: {error}"))
}

fn compile(
    composite: &Composite,
    children: &[(&str, MetricQuery)],
    window: &Window,
) -> Result<CompiledQuery, CompositeError> {
    let people = QueryScope::test();
    let admitted = admitted(composite, children)
        .unwrap_or_else(|error| panic!("the children are admitted: {error}"));

    let stacked: Vec<Stacked<'_>> = paired(composite, children)
        .into_iter()
        .map(|(alias, child)| {
            let compiled = child
                .compile_subquery(
                    &people,
                    window,
                    TableEngine::MergeTree,
                    None,
                    composite.row_limit(),
                )
                .unwrap_or_else(|error| panic!("the child compiles: {error}"));

            Stacked {
                alias,
                query: child,
                compiled,
            }
        })
        .collect();

    composite.compile(&admitted, &stacked, window)
}

fn subquery_sql(child: &MetricQuery, window: &Window, read_by: Option<u32>) -> String {
    child
        .compile_subquery(
            &QueryScope::test(),
            window,
            TableEngine::MergeTree,
            None,
            read_by,
        )
        .unwrap_or_else(|error| panic!("the child compiles: {error}"))
        .sql()
        .to_owned()
}

#[test]
fn a_child_compiled_for_a_composite_keeps_every_row_in_no_order() {
    let ordered = query(json!({
        "table": "deploys",
        "fields": [
            { "column": "team", "type": "string", "as_name": "team" },
            { "agg": "count", "type": "int", "as_name": "count" }
        ],
        "group_by": ["team"],
        "order_by": { "field": "count", "direction": "desc" }
    }));

    let sql = subquery_sql(&ordered, &Window::legacy(), None);

    assert_eq!(
        sql,
        "SELECT `team` AS `team`, count() AS `count` FROM (SELECT * FROM `deploys` WHERE \
         `insight_tenant_id` = '7e570000-0000-4000-8000-000000000001' SETTINGS asterisk_include_materialized_columns = 1, asterisk_include_alias_columns = 1) GROUP BY `team`"
    );
}

#[test]
fn a_composite_stacks_its_children_and_folds_them_by_key() {
    let incidents = per_team("incidents", &[counted()], &[]);
    let deploys = per_team("deploys", &[counted()], &[]);
    let window = Window::legacy();
    let incidents_sql = subquery_sql(&incidents, &window, None);
    let deploys_sql = subquery_sql(&deploys, &window, None);

    let compiled = compiled(
        &incidents_per_deploy(),
        &[("incidents", incidents), ("deploys", deploys)],
        &window,
    );

    assert_eq!(
        compiled.sql(),
        format!(
            "SELECT `team`, coalesce(any(`__c0`), 0) AS `incidents`, \
             coalesce(any(`__c1`), 0) AS `deploys`, \
             (`incidents` / nullIf(`deploys`, 0)) AS `incidents_per_deploy` \
             FROM (SELECT `team`, NULL AS `__c0`, `count` AS `__c1` FROM ({deploys_sql}) \
             UNION ALL SELECT `team`, `count` AS `__c0`, NULL AS `__c1` FROM ({incidents_sql})) \
             GROUP BY `team` ORDER BY `incidents_per_deploy` DESC LIMIT 50"
        )
    );
}

#[test]
fn a_windowed_composite_folds_by_the_bucket_each_child_carries() {
    let incidents = per_team("incidents", &[counted()], &[]);
    let deploys = per_team("deploys", &[counted()], &[]);
    let window = last_week(true);
    let incidents_sql = subquery_sql(&incidents, &window, Some(50));
    let deploys_sql = subquery_sql(&deploys, &window, Some(50));

    let compiled = compiled(
        &incidents_per_deploy(),
        &[("incidents", incidents), ("deploys", deploys)],
        &window,
    );

    assert_eq!(
        compiled.sql(),
        format!(
            "SELECT * EXCEPT (`__series`) FROM (SELECT *, max(`__series`) OVER () > 6 AS `__cut` \
             FROM (SELECT *, dense_rank() OVER (ORDER BY `team`) \
             AS `__series` FROM (SELECT `bucket`, `team`, coalesce(any(`__c0`), 0) AS `incidents`, \
             coalesce(any(`__c1`), 0) AS `deploys`, \
             (`incidents` / nullIf(`deploys`, 0)) AS `incidents_per_deploy` \
             FROM (SELECT `bucket`, `team`, NULL AS `__c0`, `count` AS `__c1` FROM ({deploys_sql}) \
             UNION ALL SELECT `bucket`, `team`, `count` AS `__c0`, NULL AS `__c1` \
             FROM ({incidents_sql})) \
             GROUP BY `bucket`, `team`))) WHERE `__series` <= 6 \
             ORDER BY `incidents_per_deploy` DESC LIMIT 50"
        ),
        "7 whole days and the part of the first day make 8 rows a team, so a limit of 50 rows \
         keeps 6 whole teams"
    );
}

#[test]
fn a_windowed_composite_with_more_buckets_than_its_limit_answers_only_the_buckets_that_hold_rows() {
    let incidents = per_team("incidents", &[counted()], &[]);
    let deploys = per_team("deploys", &[counted()], &[]);
    let limited = composite(json!({
        "combine": { "incidents": "incident-counts", "deploys": "deploy-counts" },
        "group_by": ["team"],
        "fields": [
            { "as_name": "incidents", "field": "incidents.count" },
            { "as_name": "deploys", "field": "deploys.count" }
        ],
        "limit": 5
    }));

    let compiled = compiled(
        &limited,
        &[("incidents", incidents), ("deploys", deploys)],
        &last_week(true),
    );

    for absent in ["WITH FILL", "__rows", "__series"] {
        assert!(
            !compiled.sql().contains(absent),
            "7 day buckets do not fit a limit of 5 rows, so neither the composite nor a child \
             fills or keeps whole series ({absent}): {}",
            compiled.sql()
        );
    }
    assert!(
        compiled
            .sql()
            .ends_with(" GROUP BY `bucket`, `team` ORDER BY `bucket` DESC, `team` LIMIT 5) ORDER BY `bucket`, `team`"),
        "{}",
        compiled.sql()
    );
}

#[test]
fn a_windowed_child_ranks_its_series_by_their_keys_whatever_its_order() {
    let ordered = query(json!({
        "table": "deploys",
        "time": { "column": "occurred_at" },
        "fields": [{ "column": "team", "type": "string", "as_name": "team" }, counted()],
        "group_by": ["team"],
        "order_by": { "field": "count", "direction": "desc" }
    }));

    let sql = subquery_sql(&ordered, &last_week(true), Some(50));

    assert!(
        sql.contains("dense_rank() OVER (ORDER BY `team`) AS `__series`")
            && !sql.contains("__score"),
        "a composite keeps the first teams by name, so its child keeps them too: {sql}"
    );
}

#[test]
fn a_windowed_child_fills_its_empty_buckets_and_is_not_cut() {
    let deploys = per_team("deploys", &[counted()], &[]);

    let sql = subquery_sql(&deploys, &last_week(true), None);

    assert!(
        sql.contains(" ORDER BY `team`, `bucket` WITH FILL FROM "),
        "{sql}"
    );
    assert!(sql.ends_with(" WHERE `__seen` > 0"), "{sql}");
}

#[test]
fn an_unbucketed_window_folds_by_the_keys_alone() {
    let incidents = per_team("incidents", &[counted()], &[]);
    let deploys = per_team("deploys", &[counted()], &[]);

    let compiled = compiled(
        &incidents_per_deploy(),
        &[("incidents", incidents), ("deploys", deploys)],
        &last_week(false),
    );

    assert!(
        compiled.sql().starts_with("SELECT `team`, ")
            && compiled.sql().contains(" GROUP BY `team` ORDER BY"),
        "{}",
        compiled.sql()
    );
}

#[test]
fn only_a_count_a_distinct_count_or_a_sum_reads_zero_where_its_child_has_no_row() {
    let incidents = per_team(
        "incidents",
        &[
            counted(),
            json!({ "column": "minutes", "type": "int", "agg": "sum", "as_name": "minutes" }),
            json!({ "column": "minutes", "type": "int", "agg": "avg", "as_name": "mean" }),
            json!({ "column": "minutes", "type": "int", "agg": "max", "as_name": "longest" }),
            json!({ "type": "float", "as_name": "per_incident", "divide": ["minutes", "count"] }),
            json!({ "column": "responder", "type": "string", "agg": "count_distinct", "as_name": "responders" }),
        ],
        &[],
    );
    let deploys = per_team("deploys", &[counted()], &[]);
    let composite = composite(json!({
        "combine": { "incidents": "incident-counts", "deploys": "deploy-counts" },
        "group_by": ["team"],
        "fields": [
            { "as_name": "count", "field": "incidents.count" },
            { "as_name": "minutes", "field": "incidents.minutes" },
            { "as_name": "mean", "field": "incidents.mean" },
            { "as_name": "longest", "field": "incidents.longest" },
            { "as_name": "per_incident", "field": "incidents.per_incident" },
            { "as_name": "deploys", "field": "deploys.count" },
            { "as_name": "responders", "field": "incidents.responders" }
        ]
    }));

    let compiled = compiled(
        &composite,
        &[("incidents", incidents), ("deploys", deploys)],
        &Window::legacy(),
    );

    for expected in [
        "coalesce(any(`__c0`), 0) AS `count`",
        "coalesce(any(`__c1`), 0) AS `minutes`",
        "any(`__c2`) AS `mean`",
        "any(`__c3`) AS `longest`",
        "any(`__c4`) AS `per_incident`",
        "coalesce(any(`__c5`), 0) AS `deploys`",
        "coalesce(any(`__c6`), 0) AS `responders`",
    ] {
        assert!(
            compiled.sql().contains(&format!(", {expected}")),
            "should select {expected}: {}",
            compiled.sql()
        );
    }
}

#[test]
fn binds_follow_the_order_the_children_appear_in() {
    let incidents = per_team(
        "incidents",
        &[counted()],
        &[json!({ "column": "severity", "type": "int", "op": "gte", "value": 2 })],
    );
    let deploys = per_team(
        "deploys",
        &[counted()],
        &[
            json!({ "column": "env", "type": "string", "op": "eq", "value": "prod" }),
            json!({ "column": "attempt", "type": "int", "op": "eq", "value": 1 }),
        ],
    );

    let compiled = compiled(
        &incidents_per_deploy(),
        &[("incidents", incidents), ("deploys", deploys)],
        &Window::legacy(),
    );

    assert_eq!(
        format!("{:?}", compiled.binds()),
        r#"[Str("prod"), Int(1), Int(2)]"#
    );
}

#[test]
fn a_composite_naming_no_order_is_ordered_by_its_keys_and_cut_where_a_plain_metric_is() {
    let cases = [
        (json!({}), " ORDER BY `team` LIMIT 1000"),
        (json!({ "limit": 20 }), " ORDER BY `team` LIMIT 20"),
        (json!({ "limit": 50_000 }), " ORDER BY `team` LIMIT 10000"),
        (
            json!({ "order_by": { "field": "bucket" } }),
            " ORDER BY `team` LIMIT 1000",
        ),
        (
            json!({ "order_by": { "field": "deploys" } }),
            " ORDER BY `deploys` ASC LIMIT 1000",
        ),
    ];

    for (extra, tail) in cases {
        let mut body = json!({
            "combine": { "incidents": "incident-counts", "deploys": "deploy-counts" },
            "group_by": ["team"],
            "fields": [
                { "as_name": "incidents", "field": "incidents.count" },
                { "as_name": "deploys", "field": "deploys.count" }
            ]
        });
        for (key, value) in extra.as_object().into_iter().flatten() {
            body[key] = value.clone();
        }

        let compiled = compiled(
            &composite(body.clone()),
            &[
                ("incidents", per_team("incidents", &[counted()], &[])),
                ("deploys", per_team("deploys", &[counted()], &[])),
            ],
            &Window::legacy(),
        );

        assert!(
            compiled.sql().ends_with(tail),
            "should end {tail:?} for {body}: {}",
            compiled.sql()
        );
    }
}

#[test]
fn a_ratio_and_the_picks_say_what_their_columns_hold() {
    let incidents = per_team(
        "incidents",
        &[
            counted(),
            json!({ "column": "minutes", "type": "int", "agg": "sum", "as_name": "minutes" }),
            json!({ "type": "float", "as_name": "share", "divide": ["minutes", "count"], "percent": true }),
        ],
        &[],
    );
    let deploys = per_team("deploys", &[counted()], &[]);
    let composite = composite(json!({
        "combine": { "incidents": "incident-counts", "deploys": "deploy-counts" },
        "group_by": ["team"],
        "fields": [
            { "as_name": "incidents", "field": "incidents.count" },
            { "as_name": "share", "field": "incidents.share" },
            { "as_name": "deploys", "field": "deploys.count" },
            { "as_name": "rate", "divide": ["incidents", "deploys"], "percent": true }
        ]
    }));

    let compiled = compiled(
        &composite,
        &[("incidents", incidents), ("deploys", deploys)],
        &Window::legacy(),
    );

    assert_eq!(compiled.percents(), ["share".to_owned(), "rate".to_owned()]);
    assert!(
        compiled
            .sql()
            .contains(", (100 * (`incidents` / nullIf(`deploys`, 0))) AS `rate`"),
        "{}",
        compiled.sql()
    );
    assert_eq!(compiled.column_type("incidents"), Some(FieldType::Int));
    assert_eq!(compiled.column_type("rate"), Some(FieldType::Float));
    assert_eq!(compiled.column_type("team"), Some(FieldType::String));
}

#[test]
fn a_composite_body_that_does_not_hold_together_is_refused() {
    let cases = [
        (json!({ "dataset": "incidents" }), "unknown field `dataset`"),
        (json!({ "filters": [] }), "unknown field `filters`"),
        (
            json!({ "combine": { "only": "incident-counts" } }),
            "combines 1",
        ),
        (
            json!({ "combine": { "bucket": "incident-counts", "deploys": "deploy-counts" } }),
            "`bucket` cannot name a combined metric",
        ),
        (
            json!({ "group_by": ["bucket"] }),
            "`bucket` cannot be a key",
        ),
        (
            json!({ "fields": [
                { "as_name": "incidents", "field": "incidents.count" },
                { "as_name": "deploys", "field": "deploys.count" },
                { "as_name": "rate", "divide": ["incidents", "outages"] }
            ] }),
            "`rate` divides `outages`",
        ),
        (
            json!({ "fields": [
                { "as_name": "rate", "divide": ["incidents", "deploys"] },
                { "as_name": "incidents", "field": "incidents.count" },
                { "as_name": "deploys", "field": "deploys.count" }
            ] }),
            "`rate` divides `incidents`",
        ),
        (
            json!({ "fields": [
                { "as_name": "incidents", "field": "incidents.count", "agg": "sum" }
            ] }),
            "unknown field `agg`",
        ),
        (
            json!({ "fields": [
                { "as_name": "incidents", "field": "incidents.count" },
                { "as_name": "deploys", "field": "outages.count" }
            ] }),
            "`deploys` reads `outages`",
        ),
        (
            json!({ "fields": [{ "as_name": "incidents", "field": "incidents.count" }] }),
            "`deploys` is combined but no field reads it",
        ),
        (
            json!({ "fields": [
                { "as_name": "team", "field": "incidents.count" },
                { "as_name": "deploys", "field": "deploys.count" }
            ] }),
            "`team` cannot name a field",
        ),
        (
            json!({ "fields": [
                { "as_name": "__c1", "field": "incidents.count" },
                { "as_name": "deploys", "field": "deploys.count" }
            ] }),
            "`__c1` cannot name a field",
        ),
        (
            json!({ "fields": [
                { "as_name": "incidents", "field": "incidents.count", "divide": ["a", "b"] },
                { "as_name": "deploys", "field": "deploys.count" }
            ] }),
            "exactly one of `field`, `divide`, `add` or `subtract`",
        ),
        (
            json!({ "order_by": { "field": "count" } }),
            "`count` cannot order the rows",
        ),
    ];

    for (overrides, said) in cases {
        refused_saying(&overrides, said);
    }
}

#[test]
fn an_add_field_that_does_not_hold_together_is_refused() {
    let cases = [
        (
            json!({ "fields": [
                { "as_name": "incidents", "field": "incidents.count" },
                { "as_name": "deploys", "field": "deploys.count" },
                { "as_name": "both", "divide": ["incidents", "deploys"], "add": ["incidents", "deploys"] }
            ] }),
            "exactly one of `field`, `divide`, `add` or `subtract`",
        ),
        (
            json!({ "fields": [
                { "as_name": "incidents", "field": "incidents.count" },
                { "as_name": "deploys", "field": "deploys.count" },
                { "as_name": "total", "add": ["incidents"] }
            ] }),
            "`total` must add two or more earlier fields",
        ),
        (
            json!({ "fields": [
                { "as_name": "incidents", "field": "incidents.count" },
                { "as_name": "deploys", "field": "deploys.count" },
                { "as_name": "total", "add": ["incidents", "outages"] }
            ] }),
            "`total` combines `outages`",
        ),
        (
            json!({ "fields": [
                { "as_name": "total", "add": ["incidents", "deploys"] },
                { "as_name": "incidents", "field": "incidents.count" },
                { "as_name": "deploys", "field": "deploys.count" }
            ] }),
            "`total` combines `incidents`",
        ),
        (
            json!({ "fields": [
                { "as_name": "incidents", "field": "incidents.count" },
                { "as_name": "deploys", "field": "deploys.count" },
                { "as_name": "total", "add": ["incidents", "incidents"] }
            ] }),
            "`total` names `incidents` more than once",
        ),
        (
            json!({ "fields": [
                { "as_name": "incidents", "field": "incidents.count" },
                { "as_name": "deploys", "field": "deploys.count" },
                { "as_name": "total", "add": ["incidents", "deploys", "incidents"] }
            ] }),
            "`total` names `incidents` more than once",
        ),
        (
            json!({ "fields": [
                { "as_name": "incidents", "field": "incidents.count" },
                { "as_name": "deploys", "field": "deploys.count" },
                { "as_name": "total", "add": ["incidents", "deploys"], "percent": true }
            ] }),
            "only a `divide` is a percentage",
        ),
    ];

    for (overrides, said) in cases {
        refused_saying(&overrides, said);
    }
}

fn refused_saying(overrides: &Value, said: &str) {
    let mut body = json!({
        "combine": { "incidents": "incident-counts", "deploys": "deploy-counts" },
        "group_by": ["team"],
        "fields": [
            { "as_name": "incidents", "field": "incidents.count" },
            { "as_name": "deploys", "field": "deploys.count" }
        ]
    });
    for (key, value) in overrides.as_object().into_iter().flatten() {
        body[key] = value.clone();
    }

    let refusal = serde_json::from_value::<Composite>(body.clone());

    let Err(error) = refusal else {
        panic!("should be refused: {body}");
    };
    assert!(
        error.to_string().contains(said),
        "should say {said:?} for {body}: {error}"
    );
}

#[test]
fn a_composite_field_reads_in_the_unit_it_declares_or_the_one_its_metric_gives() {
    let incidents = per_team(
        "incidents",
        &[
            counted(),
            json!({ "column": "minutes", "type": "int", "agg": "sum", "as_name": "minutes", "unit": "min" }),
        ],
        &[],
    );
    let deploys = per_team("deploys", &[counted()], &[]);
    let composite = composite(json!({
        "combine": { "incidents": "incident-counts", "deploys": "deploy-counts" },
        "group_by": ["team"],
        "fields": [
            { "as_name": "down", "field": "incidents.minutes" },
            { "as_name": "down_hours", "field": "incidents.minutes", "unit": "h" },
            { "as_name": "deploys", "field": "deploys.count" },
            { "as_name": "down_per_deploy", "divide": ["down", "deploys"], "unit": "min" }
        ]
    }));

    let compiled = compiled(
        &composite,
        &[("incidents", incidents), ("deploys", deploys)],
        &Window::legacy(),
    );

    assert_eq!(compiled.unit_of("down"), Some(Unit::Minutes));
    assert_eq!(compiled.unit_of("down_hours"), Some(Unit::Hours));
    assert_eq!(compiled.unit_of("deploys"), None);
    assert_eq!(compiled.unit_of("down_per_deploy"), Some(Unit::Minutes));
}

#[test]
fn a_composite_field_that_is_not_a_number_cannot_carry_a_unit() {
    let incidents = per_team(
        "incidents",
        &[
            counted(),
            json!({ "column": "opened", "type": "string", "agg": "max", "as_name": "latest" }),
        ],
        &[],
    );
    let deploys = per_team("deploys", &[counted()], &[]);
    let composite = composite(json!({
        "combine": { "incidents": "incident-counts", "deploys": "deploy-counts" },
        "group_by": ["team"],
        "fields": [
            { "as_name": "latest", "field": "incidents.latest", "unit": "d" },
            { "as_name": "deploys", "field": "deploys.count" }
        ]
    }));
    let aliases: Vec<&Alias> = composite
        .combine()
        .iter()
        .map(|combined| &combined.alias)
        .collect();
    let children = [&incidents, &deploys];
    let candidates: Vec<Candidate<'_>> = aliases
        .iter()
        .map(|alias| {
            let child = if alias.as_str() == "incidents" {
                children[0]
            } else {
                children[1]
            };
            Candidate {
                alias,
                query: child,
                kinds: child.column_kinds(None, false),
                dated: true,
            }
        })
        .collect();

    assert!(matches!(
        composite.admit(&candidates),
        Err(CompositeError::Unit(ref name)) if name == "latest"
    ));
}

#[test]
fn a_composite_combines_no_metric_that_ranks_its_own_top_groups() {
    let incidents = query(json!({
        "table": "incidents",
        "time": { "column": "occurred_at" },
        "fields": [
            { "column": "team", "type": "string", "as_name": "team" },
            { "agg": "count", "type": "int", "as_name": "count" }
        ],
        "group_by": ["team"],
        "top": { "by": "count", "n": 5, "other": true }
    }));
    let deploys = per_team("deploys", &[counted()], &[]);
    let composite = incidents_per_deploy();
    let candidates: Vec<Candidate<'_>> = composite
        .combine()
        .iter()
        .map(|combined| {
            let child = if combined.alias.as_str() == "incidents" {
                &incidents
            } else {
                &deploys
            };
            Candidate {
                alias: &combined.alias,
                query: child,
                kinds: child.column_kinds(None, false),
                dated: true,
            }
        })
        .collect();

    let admitted = composite.admit(&candidates);

    assert!(
        matches!(&admitted, Err(CompositeError::Topped(alias)) if alias == "incidents"),
        "a folded `Other` key matches no key of the other metrics: {admitted:?}"
    );
}

fn per_org(table: &str, group_by: &[&str], fields: &[Value]) -> MetricQuery {
    let mut selected: Vec<Value> = group_by
        .iter()
        .map(|key| json!({ "column": key, "type": "string", "as_name": key }))
        .collect();
    selected.extend(fields.iter().cloned());

    query(json!({
        "table": table,
        "time": { "column": "occurred_at" },
        "fields": selected,
        "group_by": group_by,
        "filters": []
    }))
}

fn both_orgs(group_by: &[&str], fields: &[Value]) -> [(&'static str, MetricQuery); 2] {
    [
        ("a", per_org("activity_a", group_by, fields)),
        ("b", per_org("activity_b", group_by, fields)),
    ]
}

fn over_both_orgs(extra: Value) -> Composite {
    let mut body = json!({ "combine": { "a": "activity-a", "b": "activity-b" } });
    if let Value::Object(entries) = extra {
        for (key, value) in entries {
            body[key.as_str()] = value;
        }
    }

    composite(body)
}

#[test]
fn a_total_adds_one_measure_over_two_sources_into_one_row() {
    let children = both_orgs(
        &[],
        &[json!({ "agg": "count", "type": "int", "as_name": "members" })],
    );
    let window = Window::legacy();
    let a_sql = subquery_sql(&children[0].1, &window, None);
    let b_sql = subquery_sql(&children[1].1, &window, None);
    let composite = over_both_orgs(json!({
        "fields": [
            { "as_name": "a_members", "field": "a.members" },
            { "as_name": "b_members", "field": "b.members" },
            { "as_name": "members", "add": ["a_members", "b_members"] }
        ]
    }));

    let compiled = compiled(&composite, &children, &window);

    assert_eq!(
        compiled.sql(),
        format!(
            "SELECT coalesce(any(`__c0`), 0) AS `a_members`, \
             coalesce(any(`__c1`), 0) AS `b_members`, \
             (`a_members` + `b_members`) AS `members` \
             FROM (SELECT `members` AS `__c0`, NULL AS `__c1` FROM ({a_sql}) \
             UNION ALL SELECT NULL AS `__c0`, `members` AS `__c1` FROM ({b_sql})) LIMIT 1000"
        )
    );
    assert_eq!(compiled.column_type("members"), Some(FieldType::Int));
}

#[test]
fn a_total_ranks_every_key_either_source_has_reading_zero_for_the_other() {
    let children = both_orgs(
        &["member"],
        &[json!({ "column": "spend", "type": "float", "agg": "sum", "as_name": "spend" })],
    );
    let composite = over_both_orgs(json!({
        "group_by": ["member"],
        "fields": [
            { "as_name": "a_spend", "field": "a.spend" },
            { "as_name": "b_spend", "field": "b.spend" },
            { "as_name": "spend", "add": ["a_spend", "b_spend"] }
        ],
        "order_by": { "field": "spend", "direction": "desc" },
        "limit": 10
    }));

    let compiled = compiled(&composite, &children, &Window::legacy());

    assert!(
        compiled.sql().starts_with(
            "SELECT `member`, coalesce(any(`__c0`), 0) AS `a_spend`, \
             coalesce(any(`__c1`), 0) AS `b_spend`, (`a_spend` + `b_spend`) AS `spend` FROM ("
        ),
        "{}",
        compiled.sql()
    );
    assert!(
        compiled
            .sql()
            .ends_with(" GROUP BY `member` ORDER BY `spend` DESC LIMIT 10"),
        "{}",
        compiled.sql()
    );
    assert_eq!(compiled.column_type("spend"), Some(FieldType::Float));
}

#[test]
fn a_share_divides_one_total_by_another() {
    let children = both_orgs(
        &[],
        &[
            json!({ "column": "active", "type": "int", "agg": "sum", "as_name": "active" }),
            json!({ "agg": "count", "type": "int", "as_name": "seats" }),
        ],
    );
    let composite = over_both_orgs(json!({
        "fields": [
            { "as_name": "a_active", "field": "a.active" },
            { "as_name": "b_active", "field": "b.active" },
            { "as_name": "a_seats", "field": "a.seats" },
            { "as_name": "b_seats", "field": "b.seats" },
            { "as_name": "active", "add": ["a_active", "b_active"] },
            { "as_name": "seats", "add": ["a_seats", "b_seats"] },
            { "as_name": "active_share", "divide": ["active", "seats"], "percent": true }
        ]
    }));

    let compiled = compiled(&composite, &children, &Window::legacy());

    assert!(
        compiled.sql().contains(
            ", (`a_active` + `b_active`) AS `active`, (`a_seats` + `b_seats`) AS `seats`, \
             (100 * (`active` / nullIf(`seats`, 0))) AS `active_share` FROM ("
        ),
        "{}",
        compiled.sql()
    );
    assert_eq!(compiled.percents(), ["active_share".to_owned()]);
}

#[test]
fn a_funnel_over_two_sources_needs_one_metric_per_source() {
    let stages = ["invited", "joined", "active", "paying"];
    let stage_counts: Vec<Value> = stages
        .iter()
        .map(|stage| {
            json!({
                "agg": "count", "type": "int", "as_name": stage,
                "when": [{ "column": "stage", "type": "string", "op": "eq", "value": stage }]
            })
        })
        .collect();
    let children = both_orgs(&[], &stage_counts);
    let mut fields = Vec::new();
    for stage in stages {
        fields.push(json!({ "as_name": format!("a_{stage}"), "field": format!("a.{stage}") }));
        fields.push(json!({ "as_name": format!("b_{stage}"), "field": format!("b.{stage}") }));
    }
    for stage in stages {
        fields
            .push(json!({ "as_name": stage, "add": [format!("a_{stage}"), format!("b_{stage}")] }));
    }
    let composite = over_both_orgs(json!({ "fields": fields }));

    let compiled = compiled(&composite, &children, &Window::legacy());

    for stage in stages {
        let total = format!(", (`a_{stage}` + `b_{stage}`) AS `{stage}`");
        assert!(
            compiled.sql().contains(&total),
            "should select {total}: {}",
            compiled.sql()
        );
    }
}

#[test]
fn a_total_reads_in_the_unit_its_addends_share() {
    let children = [
        (
            "a",
            per_org(
                "activity_a",
                &[],
                &[
                    json!({ "column": "minutes", "type": "int", "agg": "sum", "as_name": "minutes", "unit": "min" }),
                    json!({ "column": "spent", "type": "int", "agg": "sum", "as_name": "spent" }),
                ],
            ),
        ),
        (
            "b",
            per_org(
                "activity_b",
                &[],
                &[
                    json!({ "column": "minutes", "type": "int", "agg": "sum", "as_name": "minutes", "unit": "min" }),
                ],
            ),
        ),
    ];
    let cases = [
        (
            json!(["a_minutes", "b_minutes"]),
            json!(null),
            Some(Unit::Minutes),
        ),
        (
            json!(["a_spent_in_minutes", "b_minutes"]),
            json!(null),
            Some(Unit::Minutes),
        ),
        (
            json!(["b_minutes_read_as_hours", "a_minutes"]),
            json!(null),
            Some(Unit::Minutes),
        ),
        (
            json!(["a_minutes", "b_minutes"]),
            json!("h"),
            Some(Unit::Hours),
        ),
    ];

    for (addends, unit, expected) in cases {
        let composite = over_both_orgs(json!({
            "fields": [
                { "as_name": "a_minutes", "field": "a.minutes" },
                { "as_name": "a_spent_in_minutes", "field": "a.spent", "unit": "min" },
                { "as_name": "b_minutes", "field": "b.minutes" },
                { "as_name": "b_minutes_read_as_hours", "field": "b.minutes", "unit": "h" },
                { "as_name": "total", "add": addends, "unit": unit }
            ]
        }));

        let compiled = compiled(&composite, &children, &Window::legacy());

        assert_eq!(
            compiled.unit_of("total"),
            expected,
            "should read {expected:?} for {addends} with unit {unit}"
        );
    }
}

#[test]
fn a_total_of_fields_in_different_units_is_refused() {
    let children = [
        (
            "a",
            per_org(
                "activity_a",
                &[],
                &[
                    json!({ "column": "minutes", "type": "int", "agg": "sum", "as_name": "minutes", "unit": "min" }),
                    json!({ "column": "seconds", "type": "int", "agg": "sum", "as_name": "seconds", "unit": "s" }),
                ],
            ),
        ),
        (
            "b",
            per_org(
                "activity_b",
                &[],
                &[
                    json!({ "column": "minutes", "type": "int", "agg": "sum", "as_name": "minutes", "unit": "min" }),
                    counted(),
                ],
            ),
        ),
    ];
    let cases = [
        (json!(["a_minutes", "a_seconds"]), "a_seconds"),
        (json!(["a_minutes", "b_minutes", "b_count"]), "b_count"),
        (json!(["b_count", "a_minutes"]), "a_minutes"),
    ];

    for (addends, odd) in cases {
        let composite = over_both_orgs(json!({
            "fields": [
                { "as_name": "a_minutes", "field": "a.minutes" },
                { "as_name": "a_seconds", "field": "a.seconds" },
                { "as_name": "b_minutes", "field": "b.minutes" },
                { "as_name": "b_count", "field": "b.count" },
                { "as_name": "total", "add": addends }
            ]
        }));

        let refusal = admitted(&composite, &children);

        assert!(
            matches!(
                refusal,
                Err(CompositeError::Units { ref as_name, ref other, .. })
                    if as_name == "total" && other == odd
            ),
            "should refuse {addends} at {odd}: {refusal:?}"
        );
    }
}

#[test]
fn a_total_compares_the_unit_a_column_holds_not_the_unit_a_pick_names() {
    let children = [
        (
            "a",
            per_org(
                "activity_a",
                &[],
                &[
                    json!({ "column": "seconds", "type": "int", "agg": "sum", "as_name": "seconds", "unit": "s" }),
                ],
            ),
        ),
        (
            "b",
            per_org(
                "activity_b",
                &[],
                &[
                    json!({ "column": "minutes", "type": "int", "agg": "sum", "as_name": "minutes", "unit": "min" }),
                ],
            ),
        ),
    ];
    let composite = over_both_orgs(json!({
        "fields": [
            { "as_name": "a_seconds_read_as_minutes", "field": "a.seconds", "unit": "min" },
            { "as_name": "b_minutes", "field": "b.minutes" },
            { "as_name": "total", "add": ["a_seconds_read_as_minutes", "b_minutes"] }
        ]
    }));

    let refusal = admitted(&composite, &children);

    let Err(error) = refusal else {
        panic!("should refuse to add seconds to minutes: {refusal:?}");
    };
    assert!(
        error
            .to_string()
            .starts_with("`total` combines `a_seconds_read_as_minutes` (s) and `b_minutes` (min);"),
        "{error}"
    );
}

#[test]
fn a_total_of_a_field_that_is_not_a_number_is_refused() {
    let children = both_orgs(
        &[],
        &[
            counted(),
            json!({ "column": "opened", "type": "string", "agg": "max", "as_name": "latest" }),
        ],
    );
    let composite = over_both_orgs(json!({
        "fields": [
            { "as_name": "a_latest", "field": "a.latest" },
            { "as_name": "b_count", "field": "b.count" },
            { "as_name": "total", "add": ["b_count", "a_latest"] }
        ]
    }));

    let refusal = admitted(&composite, &children);

    assert!(
        matches!(
            refusal,
            Err(CompositeError::NotANumber { ref as_name, ref name })
                if as_name == "total" && name == "a_latest"
        ),
        "{refusal:?}"
    );
}

fn spend_in(currency: &str, cents: bool) -> Value {
    json!({ "column": "spend", "type": "int", "agg": "sum", "as_name": "spend",
            "money": { "currency": currency, "cents": cents } })
}

#[test]
fn a_total_of_fields_in_different_currencies_is_refused() {
    let children = [
        (
            "a",
            per_org("activity_a", &[], &[spend_in("USD", false), counted()]),
        ),
        ("b", per_org("activity_b", &[], &[spend_in("EUR", false)])),
    ];
    let cases = [
        (json!(["a_spend", "b_spend"]), "b_spend"),
        (json!(["a_spend", "a_count"]), "a_count"),
        (json!(["a_count", "a_spend"]), "a_spend"),
        (json!(["a_spend", "a_count_named_eur"]), "a_count_named_eur"),
    ];

    for (addends, odd) in cases {
        let composite = over_both_orgs(json!({
            "fields": [
                { "as_name": "a_spend", "field": "a.spend" },
                { "as_name": "a_count_named_eur", "field": "a.count", "money": { "currency": "EUR" } },
                { "as_name": "a_count", "field": "a.count" },
                { "as_name": "b_spend", "field": "b.spend" },
                { "as_name": "total", "add": addends }
            ]
        }));

        let refusal = admitted(&composite, &children);

        assert!(
            matches!(
                refusal,
                Err(CompositeError::Currencies { ref as_name, ref other, .. })
                    if as_name == "total" && other == odd
            ),
            "should refuse {addends} at {odd}: {refusal:?}"
        );
    }
}

#[test]
fn a_total_shows_the_currency_its_addends_share_in_whole_units() {
    let children = [
        ("a", per_org("activity_a", &[], &[spend_in("USD", true)])),
        (
            "b",
            per_org(
                "activity_b",
                &[],
                &[
                    json!({ "column": "spend", "type": "int", "agg": "sum", "as_name": "spend_cents" }),
                ],
            ),
        ),
    ];
    let composite = over_both_orgs(json!({
        "fields": [
            { "as_name": "a_spend", "field": "a.spend" },
            { "as_name": "b_spend", "field": "b.spend_cents", "money": { "currency": "USD", "cents": true } },
            { "as_name": "spend", "add": ["a_spend", "b_spend"] }
        ]
    }));

    let compiled = compiled(&composite, &children, &Window::legacy());

    assert_eq!(
        compiled.currencies().get("spend").map(Currency::as_str),
        Some("USD")
    );
    let sql = compiled.sql();
    assert!(
        sql.contains(" / 100) AS `b_spend`, (`a_spend` + `b_spend`) AS `spend` FROM ("),
        "the total adds the whole units of its addends and divides nothing: {sql}"
    );
    assert_eq!(
        sql.matches(" / 100)").count(),
        2,
        "the child divides `a.spend` and the composite divides `b_spend`, once each: {sql}"
    );
}

#[test]
fn a_composite_field_shows_the_currency_it_names_or_the_one_its_column_has_in_whole_units() {
    let incidents = per_team(
        "incidents",
        &[
            counted(),
            json!({ "column": "cost", "type": "int", "agg": "sum", "as_name": "cost",
                    "money": { "currency": "USD", "cents": true } }),
            json!({ "column": "fine", "type": "int", "agg": "sum", "as_name": "fine_cents" }),
        ],
        &[],
    );
    let deploys = per_team("deploys", &[counted()], &[]);
    let composite = composite(json!({
        "combine": { "incidents": "incident-counts", "deploys": "deploy-counts" },
        "group_by": ["team"],
        "fields": [
            { "as_name": "cost", "field": "incidents.cost" },
            { "as_name": "cost_restated", "field": "incidents.cost", "money": { "currency": "USD" } },
            { "as_name": "fine", "field": "incidents.fine_cents", "money": { "currency": "USD", "cents": true } },
            { "as_name": "deploys", "field": "deploys.count" },
            { "as_name": "cost_per_deploy", "divide": ["cost", "deploys"], "money": { "currency": "USD" } }
        ]
    }));

    let compiled = compiled(
        &composite,
        &[("incidents", incidents), ("deploys", deploys)],
        &Window::legacy(),
    );

    let currencies: BTreeMap<&str, String> = compiled
        .currencies()
        .iter()
        .map(|(name, currency)| (name.as_str(), String::from(currency.clone())))
        .collect();
    assert_eq!(
        currencies,
        BTreeMap::from([
            ("cost", "USD".to_owned()),
            ("cost_restated", "USD".to_owned()),
            ("fine", "USD".to_owned()),
            ("cost_per_deploy", "USD".to_owned()),
        ])
    );
    let sql = compiled.sql();
    assert_eq!(
        sql.matches(" / 100)").count(),
        2,
        "the child divides `cost` once and the composite divides only `fine`: {sql}"
    );
    assert!(sql.contains("(sum(`cost`) / 100) AS `cost`"), "{sql}");
    assert!(sql.contains(" / 100) AS `fine`"), "{sql}");
    assert_eq!(compiled.column_type("fine"), Some(FieldType::Float));
}

#[test]
fn a_composite_divide_of_money_by_a_value_that_is_not_money_keeps_the_currency() {
    let incidents = per_team(
        "incidents",
        &[
            counted(),
            json!({ "column": "cost", "type": "float", "agg": "sum", "as_name": "cost",
                    "money": { "currency": "USD" } }),
            json!({ "divide": ["cost", "count"], "type": "float", "as_name": "cost_per_incident" }),
        ],
        &[],
    );
    let deploys = per_team("deploys", &[counted()], &[]);
    let composite = composite(json!({
        "combine": { "incidents": "incident-counts", "deploys": "deploy-counts" },
        "group_by": ["team"],
        "fields": [
            { "as_name": "cost", "field": "incidents.cost" },
            { "as_name": "per_incident", "field": "incidents.cost_per_incident" },
            { "as_name": "deploys", "field": "deploys.count" },
            { "as_name": "cost_per_deploy", "divide": ["cost", "deploys"] },
            { "as_name": "cost_share", "divide": ["cost", "deploys"], "percent": true },
            { "as_name": "cost_per_cost", "divide": ["cost", "per_incident"] }
        ]
    }));

    let compiled = compiled(
        &composite,
        &[("incidents", incidents), ("deploys", deploys)],
        &Window::legacy(),
    );

    let currencies: BTreeMap<&str, String> = compiled
        .currencies()
        .iter()
        .map(|(name, currency)| (name.as_str(), String::from(currency.clone())))
        .collect();
    assert_eq!(
        currencies,
        BTreeMap::from([
            ("cost", "USD".to_owned()),
            ("per_incident", "USD".to_owned()),
            ("cost_per_deploy", "USD".to_owned()),
        ])
    );
}

fn per_team_pinned(table: &str, grain: &str) -> MetricQuery {
    query(json!({
        "table": table,
        "time": { "column": "occurred_at" },
        "fields": [{ "column": "team", "type": "string", "as_name": "team" }, counted()],
        "group_by": ["team"],
        "grain": grain
    }))
}

#[test]
fn a_composite_buckets_by_the_grain_its_metrics_pin() {
    let now = chrono::DateTime::parse_from_rfc3339("2026-09-10T15:00:00Z")
        .unwrap_or_else(|error| panic!("the synthetic clock parses: {error}"))
        .to_utc();
    let summer = RequestedRange::parse("2026-06-01/2026-09-01")
        .and_then(|range| range.resolve(now))
        .unwrap_or_else(|error| panic!("the range resolves: {error}"));

    let compiled = compiled(
        &incidents_per_deploy(),
        &[
            ("incidents", per_team_pinned("incidents", "month")),
            ("deploys", per_team_pinned("deploys", "month")),
        ],
        &summer,
    );
    let refused = admitted(
        &incidents_per_deploy(),
        &[
            ("incidents", per_team_pinned("incidents", "week")),
            ("deploys", per_team_pinned("deploys", "month")),
        ],
    );

    let sql = compiled.sql();
    assert!(
        sql.contains("STEP INTERVAL 1 MONTH") && !sql.contains("INTERVAL 1 WEEK"),
        "a 92-day range charts by week, and both metrics pin a month: {sql}"
    );
    assert!(
        sql.contains("max(`__series`) OVER () > 16 AS `__cut`"),
        "3 months in a limit of 50 rows keep 16 whole teams: {sql}"
    );
    assert!(
        matches!(
            refused,
            Err(CompositeError::Grains { ref first, first_grain, ref other, other_grain })
                if first == "deploys" && first_grain == "month"
                    && other == "incidents" && other_grain == "week"
        ),
        "{refused:?}"
    );
}

#[test]
fn a_subtract_takes_the_second_field_from_the_first_in_their_unit_and_currency() {
    let children = [
        ("a", per_org("activity_a", &[], &[spend_in("USD", false)])),
        ("b", per_org("activity_b", &[], &[spend_in("USD", false)])),
    ];
    let composite = over_both_orgs(json!({
        "fields": [
            { "as_name": "a_spend", "field": "a.spend" },
            { "as_name": "b_spend", "field": "b.spend" },
            { "as_name": "left", "subtract": ["a_spend", "b_spend"] }
        ]
    }));

    let compiled = compiled(&composite, &children, &Window::legacy());

    assert!(
        compiled.sql().contains("(`a_spend` - `b_spend`) AS `left`"),
        "{}",
        compiled.sql()
    );
    assert_eq!(
        compiled.currencies().get("left").map(Currency::as_str),
        Some("USD")
    );
}

#[test]
fn a_subtract_names_two_different_earlier_fields() {
    let refused = [
        json!({ "as_name": "left", "subtract": ["a_spend", "a_spend"] }),
        json!({ "as_name": "left", "subtract": ["a_spend"] }),
        json!({ "as_name": "left", "subtract": ["a_spend", "b_spend"], "add": ["a_spend", "b_spend"] }),
    ];

    for field in refused {
        let body = json!({
            "combine": { "a": "activity-a", "b": "activity-b" },
            "group_by": ["member"],
            "fields": [
                { "as_name": "a_spend", "field": "a.spend" },
                { "as_name": "b_spend", "field": "b.spend" },
                field
            ]
        });

        assert!(
            serde_json::from_value::<Composite>(body.clone()).is_err(),
            "should refuse: {body}"
        );
    }
}

fn priced_incidents() -> [(&'static str, MetricQuery); 2] {
    let incidents = per_team(
        "incidents",
        &[
            counted(),
            json!({ "column": "cost", "type": "int", "agg": "sum", "as_name": "cost",
                    "money": { "currency": "USD", "cents": true } }),
            json!({ "column": "fee", "type": "float", "agg": "sum", "as_name": "fee",
                    "money": { "currency": "USD" } }),
            json!({ "column": "fine", "type": "int", "agg": "sum", "as_name": "fine_cents" }),
        ],
        &[],
    );

    let deploys = per_team(
        "deploys",
        &[
            counted(),
            json!({ "column": "rollback", "type": "int", "agg": "sum", "as_name": "rollback_cents" }),
        ],
        &[],
    );

    [("incidents", incidents), ("deploys", deploys)]
}

fn over_priced_incidents(field: &Value) -> Composite {
    composite(json!({
        "combine": { "incidents": "incident-counts", "deploys": "deploy-counts" },
        "group_by": ["team"],
        "fields": [
            { "as_name": "cost", "field": "incidents.cost" },
            { "as_name": "fine", "field": "incidents.fine_cents", "money": { "currency": "USD", "cents": true } },
            { "as_name": "fine_cents", "field": "incidents.fine_cents" },
            { "as_name": "deploys", "field": "deploys.count" },
            { "as_name": "rollback_cents", "field": "deploys.rollback_cents" },
            field
        ]
    }))
}

#[test]
fn a_composite_field_refuses_a_currency_other_than_the_one_it_reads() {
    let eur = json!({ "currency": "EUR" });
    let refused = [
        json!({ "as_name": "spend", "field": "incidents.cost", "money": eur }),
        json!({ "as_name": "spend", "add": ["cost", "fine"], "money": eur }),
        json!({ "as_name": "spend", "divide": ["cost", "deploys"], "money": eur }),
        json!({ "as_name": "spend", "divide": ["deploys", "fine"], "money": eur }),
    ];

    for field in refused {
        let refusal = admitted(&over_priced_incidents(&field), &priced_incidents());

        assert!(
            matches!(
                refusal,
                Err(CompositeError::MoneyConflict {
                    ref as_name,
                    conflict: MoneyConflict::OtherCurrency { ref named, ref read },
                }) if as_name == "spend" && named.as_str() == "EUR" && read.as_str() == "USD"
            ),
            "should refuse: {field}: {refusal:?}"
        );
    }
}

#[test]
fn a_composite_field_takes_no_cents_over_money_it_reads() {
    let cents = json!({ "currency": "USD", "cents": true });
    let refused = [
        json!({ "as_name": "spend", "add": ["cost", "fine"], "money": cents }),
        json!({ "as_name": "spend", "field": "incidents.cost", "money": cents }),
        json!({ "as_name": "spend", "field": "incidents.fee", "money": cents }),
        json!({ "as_name": "spend", "divide": ["cost", "deploys"], "money": cents }),
    ];

    for field in refused {
        let refusal = admitted(&over_priced_incidents(&field), &priced_incidents());

        assert!(
            matches!(
                refusal,
                Err(CompositeError::MoneyConflict { ref as_name, conflict: MoneyConflict::Cents })
                    if as_name == "spend"
            ),
            "should refuse: {field}: {refusal:?}"
        );
    }
}

#[test]
fn a_composite_total_in_cents_of_raw_cents_divides_the_sum_once() {
    let field = json!({ "as_name": "spend", "add": ["fine_cents", "rollback_cents"],
                        "money": { "currency": "USD", "cents": true } });

    let compiled = compiled(
        &over_priced_incidents(&field),
        &priced_incidents(),
        &Window::legacy(),
    );

    let sql = compiled.sql();
    assert!(
        sql.contains("((`fine_cents` + `rollback_cents`) / 100) AS `spend`"),
        "{sql}"
    );
    assert_eq!(
        compiled.currencies().get("spend").map(Currency::as_str),
        Some("USD")
    );
}

#[test]
fn a_composite_field_refuses_money_beside_a_unit_or_a_percent_it_reads() {
    let incidents = || {
        per_team(
            "incidents",
            &[
                counted(),
                json!({ "column": "cost", "type": "int", "agg": "sum", "as_name": "cost",
                    "money": { "currency": "USD" } }),
                json!({ "column": "down_s", "type": "int", "agg": "sum", "as_name": "down", "unit": "s" }),
                json!({ "column": "opened", "type": "string", "agg": "max", "as_name": "latest" }),
                json!({ "divide": ["count", "count"], "type": "float", "as_name": "share", "percent": true }),
            ],
            &[],
        )
    };
    let usd = json!({ "currency": "USD" });
    let refused = [
        json!({ "as_name": "spend", "field": "incidents.cost", "unit": "h" }),
        json!({ "as_name": "spend", "field": "incidents.down", "money": usd }),
        json!({ "as_name": "spend", "field": "incidents.share", "money": usd }),
        json!({ "as_name": "spend", "field": "incidents.latest", "money": usd }),
    ];

    for field in refused {
        let composite = composite(json!({
            "combine": { "incidents": "incident-counts", "deploys": "deploy-counts" },
            "group_by": ["team"],
            "fields": [{ "as_name": "deploys", "field": "deploys.count" }, field.clone()]
        }));
        let children = [
            ("incidents", incidents()),
            ("deploys", per_team("deploys", &[counted()], &[])),
        ];

        let refusal = admitted(&composite, &children);

        assert!(
            matches!(refusal, Err(CompositeError::Money(ref name)) if name == "spend"),
            "should refuse: {field}: {refusal:?}"
        );
    }
}

#[test]
fn a_composite_field_refuses_money_beside_a_unit_or_a_percent() {
    let usd = json!({ "currency": "USD" });
    let refused = [
        json!({ "as_name": "spend", "field": "incidents.count", "unit": "h", "money": usd }),
        json!({ "as_name": "spend", "divide": ["incidents", "deploys"], "percent": true, "money": usd }),
    ];

    for field in refused {
        let body = json!({
            "combine": { "incidents": "incident-counts", "deploys": "deploy-counts" },
            "group_by": ["team"],
            "fields": [
                { "as_name": "incidents", "field": "incidents.count" },
                { "as_name": "deploys", "field": "deploys.count" },
                field.clone()
            ]
        });

        let refusal = serde_json::from_value::<Composite>(body);

        let Err(error) = refusal else {
            panic!("should be refused: {field}");
        };
        assert!(
            error
                .to_string()
                .contains("`spend` is an amount of `money`"),
            "{field}: {error}"
        );
    }
}
