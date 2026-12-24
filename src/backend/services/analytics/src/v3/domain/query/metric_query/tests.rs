use serde_json::json;

use super::field::{MAX_IDENTIFIER_CHARS, coerce_value};
use super::*;
use crate::v3::domain::query::metric_query::TableEngine;
use crate::v3::domain::query::time_window::{RequestedRange, Window, WindowRequest};

fn query(value: serde_json::Value) -> MetricQuery {
    serde_json::from_value(value).unwrap_or_else(|error| panic!("valid metric: {error}"))
}

fn people() -> QueryScope {
    QueryScope::test()
}

#[test]
fn a_plain_column_selected_beside_an_aggregate_must_be_grouped() {
    let mixed = query(json!({
        "table": "events",
        "fields": [
            { "json": "author", "type": "string", "as_name": "author" },
            { "json": "lines", "type": "int", "agg": "sum", "as_name": "lines" }
        ],
        "group_by": [],
        "filters": []
    }));

    let refusal = mixed.compile(&people());

    assert!(
        matches!(&refusal, Err(MetricQueryError::Ungrouped(name)) if name == "author"),
        "ClickHouse would refuse this itself, and only after the caller got a 500: {refusal:?}"
    );
}

fn window(token: &str, bucketed: bool) -> crate::v3::domain::query::time_window::Window {
    let now = chrono::DateTime::parse_from_rfc3339("2026-09-10T15:00:00Z")
        .unwrap_or_else(|error| panic!("the synthetic clock parses: {error}"))
        .to_utc();
    let resolved = RequestedRange::parse(token)
        .and_then(|range| range.resolve(now))
        .unwrap_or_else(|error| panic!("`{token}` resolves: {error}"));

    if bucketed {
        resolved
    } else {
        resolved.unbucketed()
    }
}

fn timed_metric(time: &serde_json::Value) -> MetricQuery {
    query(json!({
        "table": "events",
        "time": time,
        "fields": [{ "agg": "count", "type": "int", "as_name": "total" }],
        "filters": []
    }))
}

fn compiled(
    metric: &MetricQuery,
    token: &str,
    bucketed: bool,
    engine: TableEngine,
) -> CompiledQuery {
    metric
        .compile_window(&people(), &window(token, bucketed), engine, None)
        .unwrap_or_else(|error| panic!("`{token}` compiles: {error}"))
}

#[test]
fn json_and_column_clocks_compile_as_datetime_sources() {
    let json_clock = timed_metric(&json!({ "json": "occurred_at" }));
    let column_clock = timed_metric(&json!({ "column": "occurred_at", "type": "datetime" }));

    let json_sql = compiled(&json_clock, "P7D", true, TableEngine::MergeTree).sql;
    let column_sql = compiled(&column_clock, "P7D", true, TableEngine::MergeTree).sql;

    assert!(
        json_sql
            .contains("parseDateTimeBestEffortOrNull(JSONExtractString(raw_data, 'occurred_at'))"),
        "{json_sql}"
    );
    assert!(
        column_sql.contains("toStartOfDay(toDateTime(`occurred_at`, 'UTC'), 'UTC') AS `bucket`"),
        "{column_sql}"
    );
}

#[test]
fn a_clock_reads_the_payload_column_it_names() {
    let metric = timed_metric(&json!({
        "column": "event_json", "json": "occurred_at", "type": "datetime"
    }));

    let compiled = metric
        .compile_window(
            &people(),
            &window("P7D", true),
            TableEngine::MergeTree,
            None,
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled.sql.contains(
            "parseDateTimeBestEffortOrNull(JSONExtractString(`event_json`, 'occurred_at'))"
        ),
        "{}",
        compiled.sql
    );
}

#[test]
fn a_clock_reads_a_json_key_by_the_same_rule_a_field_does() {
    let metric = timed_metric(&json!({ "json": "meta.Occurred At", "type": "datetime" }));

    let compiled = compiled(&metric, "P7D", true, TableEngine::MergeTree);

    assert!(
        compiled.sql.contains(
            "parseDateTimeBestEffortOrNull(JSONExtractString(raw_data, 'meta', 'Occurred At'))"
        ),
        "{}",
        compiled.sql
    );
}

#[test]
fn malformed_or_non_datetime_clocks_are_refused() {
    for time in [
        json!({}),
        json!({ "column": "not-safe`", "type": "datetime" }),
        json!({ "column": "at", "type": "string" }),
    ] {
        let metric = timed_metric(&time);
        assert!(
            metric
                .compile_window(
                    &people(),
                    &window("P7D", true),
                    TableEngine::MergeTree,
                    None
                )
                .is_err(),
            "should reject {time}"
        );
    }
}

#[test]
fn a_bucket_is_injected_into_select_grouping_and_default_order() {
    let metric = timed_metric(&json!({ "column": "occurred_at" }));
    let compiled = compiled(&metric, "PQC", true, TableEngine::MergeTree);

    assert!(
        compiled.sql.contains(
            "(SELECT toStartOfWeek(toDateTime(`occurred_at`, 'UTC'), 1, 'UTC') AS `bucket`, count() AS `total`"
        ),
        "{}",
        compiled.sql
    );
    assert!(
        compiled
            .sql
            .contains("GROUP BY `bucket` ORDER BY `bucket` WITH FILL"),
        "{}",
        compiled.sql
    );
    assert!(
        compiled.sql.ends_with(" ORDER BY `bucket` LIMIT 1000"),
        "{}",
        compiled.sql
    );
    assert_eq!(compiled.binds.len(), 4);
}

#[test]
fn an_unbucketed_window_keeps_its_half_open_predicates() {
    let metric = timed_metric(&json!({ "column": "occurred_at" }));
    let compiled = compiled(&metric, "P30D", false, TableEngine::MergeTree);

    assert!(!compiled.sql.contains(" AS `bucket`"), "{}", compiled.sql);
    assert!(
        compiled.sql.contains(
            "WHERE `occurred_at` >= fromUnixTimestamp64Milli(?, 'UTC') AND `occurred_at` < fromUnixTimestamp64Milli(?, 'UTC')"
        ),
        "{}",
        compiled.sql
    );
}

#[test]
fn a_filter_or_a_condition_on_the_clock_narrows_the_rows_inside_the_window() {
    let filtered = query(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "fields": [
            { "agg": "count", "type": "int", "as_name": "total" },
            { "agg": "count", "type": "int", "as_name": "late",
              "when": [{ "column": "occurred_at", "type": "string", "op": "gte", "value": "2026-09-08" }] }
        ],
        "filters": [{ "column": "occurred_at", "type": "string", "op": "gte", "value": "2026-09-05" }]
    }));

    let compiled = compiled(&filtered, "P7D", true, TableEngine::MergeTree);

    let sql = &compiled.sql;
    assert!(
        sql.contains("countIf(`occurred_at` >= ?) AS `late`"),
        "{sql}"
    );
    assert!(
        sql.contains(
            "`occurred_at` < fromUnixTimestamp64Milli(?, 'UTC') AND `occurred_at` >= ? GROUP BY"
        ),
        "{sql}"
    );
}

#[test]
fn bucket_is_reserved_for_the_bucket_of_a_windowed_run() {
    let colliding = query(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "fields": [{ "column": "kind", "type": "string", "as_name": "bucket" }],
        "filters": []
    }));

    assert!(matches!(
        colliding.compile_window(
            &people(),
            &window("P7D", true),
            TableEngine::MergeTree,
            None
        ),
        Err(MetricQueryError::BucketAlias)
    ));
}

#[test]
fn a_direct_window_on_a_clockless_metric_is_refused() {
    let metric = query(json!({
        "table": "events",
        "fields": [{ "agg": "count", "type": "int", "as_name": "total" }]
    }));

    assert!(matches!(
        metric.compile_window(
            &people(),
            &window("P7D", false),
            TableEngine::MergeTree,
            None
        ),
        Err(MetricQueryError::ClocklessWindow)
    ));
    assert!(metric.compile(&people()).is_ok());
}

#[test]
fn a_refused_field_names_its_place_and_a_divide_with_no_type_says_what_to_add() {
    let cases = [
        (
            json!({ "divide": ["spend", "runs"], "as_name": "per_run" }),
            "fields[2] `per_run` has no `type`; a `divide` answers a number",
        ),
        (
            json!({ "column": "cost", "type": "number", "as_name": "cost" }),
            "fields[2] `cost`: unknown variant `number`",
        ),
    ];

    for (field, said) in cases {
        let body = json!({
            "table": "silver.runs",
            "fields": [
                { "column": "cost", "type": "float", "agg": "sum", "as_name": "spend" },
                { "agg": "count", "type": "int", "as_name": "runs" },
                field
            ]
        });

        let refusal = serde_json::from_value::<MetricQuery>(body)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();

        assert!(refusal.contains(said), "should say `{said}`: {refusal}");
    }
}

#[test]
fn a_window_on_a_metric_with_no_time_source_says_how_to_add_one() {
    assert!(
        MetricQueryError::ClocklessWindow
            .to_string()
            .contains("add `time` naming the column that dates each row")
    );
}

#[test]
fn finite_metric_caps_reject_wider_and_unbounded_windows() {
    let metric = query(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "max_range": "P30D",
        "fields": [{ "agg": "count", "type": "int", "as_name": "total" }]
    }));

    assert!(
        metric
            .compile_window(
                &people(),
                &window("P30D", false),
                TableEngine::MergeTree,
                None
            )
            .is_ok()
    );
    assert!(matches!(
        metric.compile_window(
            &people(),
            &window("P1Y", false),
            TableEngine::MergeTree,
            None
        ),
        Err(MetricQueryError::RangeExceedsMaximum(_))
    ));
    assert!(matches!(
        metric.compile_window(
            &people(),
            &window("inf", false),
            TableEngine::MergeTree,
            None
        ),
        Err(MetricQueryError::RangeExceedsMaximum(_))
    ));
}

fn admissions(range: &str, max_range: &str, now: &str) -> (bool, bool) {
    let metric = query(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "max_range": max_range,
        "fields": [{ "agg": "count", "type": "int", "as_name": "total" }]
    }));
    let at = chrono::DateTime::parse_from_rfc3339(now)
        .unwrap_or_else(|error| panic!("`{now}` parses: {error}"))
        .to_utc();
    let current = WindowRequest::parse(Some(range), None)
        .unwrap_or_else(|error| panic!("`{range}` parses: {error}"));
    let previous = current
        .clone()
        .previous()
        .unwrap_or_else(|error| panic!("`{range}` has a previous period: {error}"));

    let admitted = |request: &WindowRequest| {
        let window = request
            .resolve(at)
            .unwrap_or_else(|error| panic!("`{range}` resolves at {now}: {error}"));
        match metric.compile_window(&people(), &window, TableEngine::MergeTree, None) {
            Ok(_) => true,
            Err(MetricQueryError::RangeExceedsMaximum(_)) => false,
            Err(error) => panic!("only the maximum may refuse `{range}` at {now}: {error}"),
        }
    };

    (admitted(&current), admitted(&previous))
}

#[test]
fn a_calendar_month_the_maximum_admits_also_admits_the_longer_month_before() {
    assert_eq!(
        admissions("PMC", "P30D", "2026-12-02T09:00:00Z"),
        (true, true),
        "should admit November and the 31-day October before it"
    );
}

#[test]
fn a_calendar_month_wider_than_the_maximum_refuses_its_previous_month_too() {
    assert_eq!(
        admissions("PMC", "P30D", "2026-11-15T09:00:00Z"),
        (false, false),
        "should refuse October and the 30-day September before it"
    );
}

#[test]
fn a_rolling_range_admits_its_previous_period_as_it_admits_its_current_one() {
    for (range, max_range, admitted) in [("P30D", "P30D", true), ("P1Y", "P30D", false)] {
        assert_eq!(
            admissions(range, max_range, "2026-09-10T15:00:00Z"),
            (admitted, admitted),
            "{range} under max_range {max_range}"
        );
    }
}

#[test]
fn a_previous_run_is_admitted_exactly_when_its_current_run_is_admitted() {
    let ranges = [
        "PDC",
        "P7D",
        "P30D",
        "PMC",
        "PQC",
        "P1Y",
        "2026-10-01/2026-11-01",
        "2027-02-01/2027-03-01",
    ];
    let maximums = ["P7D", "P30D", "P91D", "P1M", "P3M", "P1Y"];
    let instants = [
        "2026-01-01T00:00:00Z",
        "2026-03-31T23:00:00Z",
        "2026-04-30T23:00:00Z",
        "2026-11-15T09:00:00Z",
        "2026-12-02T09:00:00Z",
        "2026-12-31T23:00:00Z",
        "2027-02-28T12:00:00Z",
        "2027-03-01T00:00:00Z",
        "2027-05-10T09:00:00Z",
        "2028-02-29T12:00:00Z",
        "2028-03-01T00:00:00Z",
        "2028-05-10T09:00:00Z",
    ];

    for range in ranges {
        for max_range in maximums {
            for now in instants {
                let (current, previous) = admissions(range, max_range, now);
                assert_eq!(
                    current, previous,
                    "{range} under max_range {max_range} at {now}: current admitted {current}, previous admitted {previous}"
                );
            }
        }
    }
}

#[test]
fn replacing_engines_alone_compile_with_final() {
    let metric = timed_metric(&json!({ "column": "occurred_at" }));
    let plain = compiled(&metric, "P7D", false, TableEngine::MergeTree);
    let replacing = compiled(&metric, "P7D", false, TableEngine::ReplacingMergeTree);

    assert!(plain.sql.contains("FROM `events` WHERE"), "{}", plain.sql);
    assert!(
        replacing.sql.contains("FROM `events` FINAL WHERE"),
        "{}",
        replacing.sql
    );
}

#[test]
fn a_ratio_over_two_aggregates_needs_no_group_by_of_its_own() {
    let rate = query(json!({
        "table": "events",
        "fields": [
            { "column": "value", "type": "int", "agg": "sum", "as_name": "passed" },
            { "column": "value", "type": "int", "agg": "sum", "as_name": "runs" },
            { "type": "float", "as_name": "rate", "divide": ["passed", "runs"], "percent": true }
        ],
        "group_by": [],
        "filters": []
    }));

    assert!(rate.compile(&people()).is_ok());
}

#[test]
fn final_follows_the_fact_alias_when_identity_joins_require_one() {
    let metric = query(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "fields": [
            { "column": "actor", "type": "string", "as_name": "actor", "person": "email" },
            { "agg": "count", "type": "int", "as_name": "total" }
        ],
        "group_by": ["actor"]
    }));

    let compiled = compiled(&metric, "P7D", true, TableEngine::ReplacingMergeTree);

    assert!(
        compiled
            .sql
            .contains("FROM (SELECT * FROM `events` FINAL WHERE `insight_tenant_id` = '7e570000-0000-4000-8000-000000000001' SETTINGS asterisk_include_materialized_columns = 1, asterisk_include_alias_columns = 1) AS `__f` LEFT JOIN"),
        "{}",
        compiled.sql
    );
}

#[test]
fn an_undated_query_counts_the_rows_without_a_clock() {
    let metric = timed_metric(&json!({ "column": "occurred_at" }));

    let undated = metric
        .undated_query(TableEngine::MergeTree, None, &people())
        .unwrap_or_else(|error| panic!("the undated count compiles: {error}"))
        .unwrap_or_else(|| panic!("a clocked metric has an undated count"));

    assert_eq!(
        undated.sql,
        "SELECT countIf(isNull(`occurred_at`)) AS undated FROM (SELECT * FROM `events` WHERE `insight_tenant_id` = '7e570000-0000-4000-8000-000000000001' SETTINGS asterisk_include_materialized_columns = 1, asterisk_include_alias_columns = 1)"
    );
}

#[test]
fn an_undated_query_reads_the_same_rows_the_metric_does() {
    let metric = query(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "fields": [{ "agg": "count", "type": "int", "as_name": "total" }],
        "filters": [{ "column": "repo", "type": "string", "op": "eq", "value": "one" }]
    }));

    let undated = metric
        .undated_query(TableEngine::ReplacingMergeTree, None, &people())
        .unwrap_or_else(|error| panic!("the undated count compiles: {error}"))
        .unwrap_or_else(|| panic!("a clocked metric has an undated count"));

    assert!(
        undated.sql.contains("FROM (SELECT * FROM `events` FINAL WHERE `insight_tenant_id` = '7e570000-0000-4000-8000-000000000001' SETTINGS asterisk_include_materialized_columns = 1, asterisk_include_alias_columns = 1) WHERE `repo` = ?"),
        "{}",
        undated.sql
    );
    assert_eq!(undated.binds.len(), 1);
}

#[test]
fn a_clockless_metric_has_no_undated_count_to_read() {
    let metric = timed_metric(&serde_json::Value::Null);

    let undated = metric
        .undated_query(TableEngine::MergeTree, None, &people())
        .unwrap_or_else(|error| panic!("a clockless metric is not an error: {error}"));

    assert!(undated.is_none());
}

#[test]
fn an_all_time_window_leaves_out_the_rows_with_no_clock() {
    let metric = timed_metric(&json!({ "column": "occurred_at" }));

    let compiled = compiled(&metric, "inf", true, TableEngine::MergeTree);

    assert!(
        compiled.sql.contains("WHERE `occurred_at` IS NOT NULL"),
        "{}",
        compiled.sql
    );
}

#[test]
fn a_json_clock_reads_a_missing_key_as_no_clock_rather_than_a_failure() {
    let metric = timed_metric(&json!({ "json": "occurred_at" }));

    let compiled = compiled(&metric, "P7D", true, TableEngine::MergeTree);

    assert!(
        compiled
            .sql
            .contains("parseDateTimeBestEffortOrNull(JSONExtractString(raw_data, 'occurred_at'))"),
        "{}",
        compiled.sql
    );
}

#[test]
fn only_a_clocked_run_exposes_the_injected_bucket_column() {
    let metric = timed_metric(&json!({ "column": "occurred_at" }));

    assert_eq!(metric.column_names(true), ["bucket", "total"]);
    assert_eq!(metric.column_names(false), ["total"]);
}

fn merged_by_author(person: &str) -> MetricQuery {
    query(json!({
        "table": "silver.class_git_pull_requests",
        "fields": [
            { "column": "author_email", "type": "string", "as_name": "author", "person": person },
            { "agg": "count", "column": "pr_id", "type": "int", "as_name": "merged" }
        ],
        "group_by": ["author"],
        "filters": [{ "column": "state", "type": "string", "op": "eq", "value": "MERGED" }],
        "order_by": { "field": "merged", "direction": "desc" }
    }))
}

#[test]
fn a_field_aggregates_only_what_its_own_condition_matches_and_a_sum_of_no_match_is_zero() {
    let metric = query(json!({
        "database": "insight",
        "table": "ci_metric_observations",
        "fields": [
            { "column": "value", "type": "int", "agg": "sum", "as_name": "passed",
              "when": [{ "column": "measure_key", "type": "string", "op": "eq",
                         "value": "gate_passed" }] },
            { "column": "value", "type": "int", "agg": "sum", "as_name": "runs",
              "when": [{ "column": "measure_key", "type": "string", "op": "eq",
                         "value": "gate_runs" }] }
        ],
        "group_by": [],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .contains("ifNull(sumIf(`value`, `measure_key` = ?), 0) AS `passed`"),
        "{}",
        compiled.sql
    );
    assert_eq!(
        compiled.binds,
        vec!["gate_passed".to_owned(), "gate_runs".to_owned()]
    );
}

#[test]
fn a_condition_on_a_count_needs_no_column() {
    let metric = query(json!({
        "table": "events",
        "fields": [
            { "agg": "count", "type": "int", "as_name": "merged",
              "when": [{ "json": "state", "type": "string", "op": "eq",
                         "value": "MERGED" }] }
        ],
        "group_by": [],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .contains("countIf(JSONExtractString(raw_data, 'state') = ?) AS `merged`"),
        "{}",
        compiled.sql
    );
}

#[test]
fn a_ratio_divides_two_of_the_querys_own_fields() {
    let metric = query(json!({
        "database": "insight",
        "table": "ci_metric_observations",
        "fields": [
            { "column": "value", "type": "int", "agg": "sum", "as_name": "passed" },
            { "column": "value", "type": "int", "agg": "sum", "as_name": "runs" },
            { "divide": ["passed", "runs"], "type": "float", "as_name": "pass_rate" }
        ],
        "group_by": [],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .contains("(`passed` / nullIf(`runs`, 0)) AS `pass_rate`"),
        "{}",
        compiled.sql
    );
}

#[test]
fn a_ratio_can_read_as_a_percentage() {
    let metric = query(json!({
        "table": "events",
        "fields": [
            { "agg": "count", "type": "int", "as_name": "part" },
            { "agg": "count", "type": "int", "as_name": "whole" },
            { "divide": ["part", "whole"], "percent": true, "type": "float",
              "as_name": "share" }
        ],
        "group_by": [],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .contains("(100 * (`part` / nullIf(`whole`, 0))) AS `share`"),
        "{}",
        compiled.sql
    );
    assert_eq!(compiled.percents, ["share"]);
}

#[test]
fn a_field_marked_exact_is_named_so_its_digits_are_drawn_unrounded() {
    let metric = query(json!({
        "table": "events",
        "fields": [
            { "column": "day", "type": "string", "as_name": "day" },
            { "column": "value", "type": "float", "agg": "sum", "as_name": "rounded" },
            { "column": "value", "type": "float", "agg": "sum", "as_name": "spent",
              "exact": true }
        ],
        "group_by": ["day"],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert_eq!(compiled.exacts, ["spent"]);
}

#[test]
fn a_ratio_naming_a_field_that_is_not_there_is_refused() {
    let metric = query(json!({
        "table": "events",
        "fields": [
            { "agg": "count", "type": "int", "as_name": "part" },
            { "divide": ["part", "nothing_like_this"], "type": "float",
              "as_name": "share" }
        ],
        "group_by": [],
        "filters": []
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::Ratio(_))
    ));
}

#[test]
fn a_ratio_reading_a_field_declared_after_it_is_refused() {
    let metric = query(json!({
        "table": "events",
        "fields": [
            { "divide": ["part", "whole"], "type": "float", "as_name": "share" },
            { "agg": "count", "type": "int", "as_name": "part" },
            { "agg": "count", "type": "int", "as_name": "whole" }
        ],
        "group_by": [],
        "filters": []
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::Ratio(_))
    ));
}

#[test]
fn a_ratio_needs_exactly_two_fields_to_divide() {
    let metric = query(json!({
        "table": "events",
        "fields": [
            { "agg": "count", "type": "int", "as_name": "part" },
            { "divide": ["part"], "type": "float", "as_name": "share" }
        ],
        "group_by": [],
        "filters": []
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::Ratio(_))
    ));
}

#[test]
fn a_field_condition_binds_before_the_query_wide_filters() {
    let metric = query(json!({
        "database": "insight",
        "table": "ci_metric_observations",
        "fields": [
            { "column": "value", "type": "int", "agg": "sum", "as_name": "passed",
              "when": [{ "column": "measure_key", "type": "string", "op": "eq",
                         "value": "gate_passed" }] }
        ],
        "group_by": [],
        "filters": [
            { "column": "metric_date", "type": "string", "op": "gte",
              "value": "2026-08-09" }
        ]
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert_eq!(
        compiled.binds,
        vec!["gate_passed".to_owned(), "2026-08-09".to_owned()]
    );
}

#[test]
fn a_person_column_selects_the_name_identity_knows() {
    let compiled = merged_by_author("email")
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled.sql.contains(
            "coalesce(nullIf(`__p0`.`display_name`, ''), `__f`.`author_email`) AS `author`"
        ),
        "{}",
        compiled.sql
    );
    assert!(
        compiled.sql.contains(
            "LEFT JOIN __people_by_email AS `__p0` ON `__p0`.`handle` = `__f`.`author_email`"
        ),
        "{}",
        compiled.sql
    );
    assert!(
        compiled
            .sql
            .contains("FROM (SELECT * FROM `silver`.`class_git_pull_requests` WHERE `insight_tenant_id` = '7e570000-0000-4000-8000-000000000001' SETTINGS asterisk_include_materialized_columns = 1, asterisk_include_alias_columns = 1) AS `__f`"),
        "{}",
        compiled.sql
    );
}

#[test]
fn the_latest_name_wins_before_anything_joins_to_it() {
    let compiled = merged_by_author("email")
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled.sql.starts_with(
            "WITH __person_name AS (SELECT `person_id`, argMax(`value_effective`, (`created_at`, `value_effective`)) AS `display_name` FROM `identity`.`identity_persons` WHERE `insight_tenant_id` = '7e570000-0000-4000-8000-000000000001' AND `value_type` = 'display_name' GROUP BY `person_id`)"
        ),
        "{}",
        compiled.sql
    );
}

#[test]
fn resolving_a_name_qualifies_every_other_read() {
    let compiled = merged_by_author("email")
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled.sql.contains("count(`__f`.`pr_id`) AS `merged`"),
        "{}",
        compiled.sql
    );
    assert!(
        compiled.sql.contains("WHERE `__f`.`state` = ?"),
        "{}",
        compiled.sql
    );
    assert_eq!(compiled.binds, vec!["MERGED".to_owned()]);
}

#[test]
fn a_query_that_names_no_person_joins_nothing() {
    let compiled = query(json!({
        "table": "silver.class_git_pull_requests",
        "fields": [{ "column": "author_email", "type": "string", "as_name": "author" }],
        "group_by": ["author"],
        "filters": []
    }))
    .compile(&people())
    .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(!compiled.sql.contains("WITH "), "{}", compiled.sql);
    assert!(!compiled.sql.contains("JOIN"), "{}", compiled.sql);
    assert!(!compiled.sql.contains("__f"), "{}", compiled.sql);
}

#[test]
fn a_person_id_is_compared_as_text() {
    let compiled = query(json!({
        "table": "silver.class_git_pull_requests",
        "fields": [
            { "column": "author_person_id", "type": "string", "as_name": "author", "person": "id" },
            { "agg": "count", "type": "int", "as_name": "prs" }
        ],
        "group_by": ["author"],
        "filters": []
    }))
    .compile(&people())
    .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled.sql.contains(
            "LEFT JOIN __people_by_id AS `__p0` ON `__p0`.`handle` = toString(`__f`.`author_person_id`)"
        ),
        "{}",
        compiled.sql
    );
    assert!(
        compiled
            .sql
            .contains("__people_by_id AS (SELECT toString(`i`.`person_id`) AS `handle`"),
        "{}",
        compiled.sql
    );
}

#[test]
fn two_person_columns_resolve_one_each() {
    let compiled = query(json!({
        "table": "silver.class_git_pr_review_events",
        "fields": [
            { "column": "author_email", "type": "string", "as_name": "author", "person": "email" },
            { "column": "actor_person_id", "type": "string", "as_name": "reviewer", "person": "id" },
            { "agg": "count", "type": "int", "as_name": "reviews" }
        ],
        "group_by": ["author", "reviewer"],
        "filters": []
    }))
    .compile(&people())
    .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(compiled.sql.contains("AS `__p0`"), "{}", compiled.sql);
    assert!(compiled.sql.contains("AS `__p1`"), "{}", compiled.sql);
    assert_eq!(
        after_the_people(&compiled.sql).matches("LEFT JOIN").count(),
        2,
        "{}",
        compiled.sql
    );
}

#[test]
fn a_person_inside_the_payload_resolves_the_same_way() {
    let compiled = query(json!({
        "table": "events",
        "fields": [
            { "json": "author", "type": "string", "as_name": "author", "person": "email" },
            { "agg": "sum", "json": "lines", "type": "int", "as_name": "lines" }
        ],
        "group_by": ["author"],
        "filters": []
    }))
    .compile(&people())
    .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .contains("ON `__p0`.`handle` = JSONExtractString(`__f`.raw_data, 'author')"),
        "{}",
        compiled.sql
    );
}

#[test]
fn the_identity_database_is_whatever_the_stand_configured() {
    let compiled = merged_by_author("email")
        .compile(&crate::v3::domain::query::metric_query::QueryScope::over_identity("identity_two"))
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled.sql.contains("`identity_two`.`identity_persons`"),
        "{}",
        compiled.sql
    );
}

#[test]
fn an_identity_database_outside_the_charset_is_refused() {
    assert!(matches!(
        merged_by_author("email").compile(
            &crate::v3::domain::query::metric_query::QueryScope::over_identity(
                "identity`; DROP TABLE x; --"
            )
        ),
        Err(MetricQueryError::Identifier(_))
    ));
}

#[test]
fn a_grouped_count_compiles_to_json_extraction_over_the_payload() {
    let metric = query(json!({
        "table": "events",
        "fields": [
            { "json": "day", "type": "string", "as_name": "day" },
            { "json": "lines", "type": "int", "agg": "sum", "as_name": "lines" }
        ],
        "group_by": ["day"],
        "filters": [],
        "limit": 100
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert_eq!(
        compiled.sql,
        "SELECT JSONExtractString(raw_data, 'day') AS `day`, \
         sum(JSONExtractInt(raw_data, 'lines')) AS `lines` \
         FROM (SELECT * FROM `events` WHERE `insight_tenant_id` = \
         '7e570000-0000-4000-8000-000000000001' SETTINGS asterisk_include_materialized_columns = 1, asterisk_include_alias_columns = 1) GROUP BY `day` ORDER BY `day` LIMIT 100"
    );
    assert!(compiled.binds.is_empty());
}

#[test]
fn filters_bind_their_values() {
    let metric = query(json!({
        "table": "events",
        "fields": [{ "json": "author", "type": "string", "as_name": "author" }],
        "group_by": [],
        "filters": [
            { "json": "event", "type": "string", "op": "eq", "value": "commit" }
        ]
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .contains("WHERE JSONExtractString(raw_data, 'event') = ?")
    );
    assert_eq!(compiled.binds, vec!["commit".to_owned()]);
}

#[test]
fn an_identifier_outside_the_charset_is_refused() {
    let metric = query(json!({
        "table": "events`; DROP TABLE events; --",
        "fields": [{ "json": "day", "type": "string", "as_name": "day" }],
        "group_by": [],
        "filters": []
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::Identifier(_))
    ));
}

#[test]
fn ordering_by_a_selected_value_beats_the_grouping_order() {
    let metric = query(json!({
        "table": "events",
        "fields": [
            { "json": "author", "type": "string", "as_name": "author" },
            { "json": "lines", "type": "int", "agg": "sum", "as_name": "total_lines" }
        ],
        "group_by": ["author"],
        "filters": [],
        "order_by": { "field": "total_lines", "direction": "desc" },
        "limit": 1
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("the query compiles: {error}"));

    assert!(
        compiled.sql.contains("ORDER BY `total_lines` DESC"),
        "{}",
        compiled.sql
    );
    assert_eq!(
        compiled.sql.matches("ORDER BY").count(),
        1,
        "{}",
        compiled.sql
    );
    assert!(compiled.sql.ends_with(" LIMIT 1"), "{}", compiled.sql);
}

#[test]
fn ordering_defaults_to_ascending() {
    let metric = query(json!({
        "table": "events",
        "fields": [{ "json": "day", "type": "string", "as_name": "day" }],
        "group_by": [],
        "filters": [],
        "order_by": { "field": "day" }
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("the query compiles: {error}"));

    assert!(
        compiled.sql.contains("ORDER BY `day` ASC"),
        "{}",
        compiled.sql
    );
}

#[test]
fn ordering_by_a_column_the_query_does_not_select_is_refused() {
    let metric = query(json!({
        "table": "events",
        "fields": [{ "json": "day", "type": "string", "as_name": "day" }],
        "group_by": [],
        "filters": [],
        "order_by": { "field": "lines" }
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::OrderBy(_))
    ));
}

#[test]
fn counting_rows_needs_no_column() {
    let metric = query(json!({
        "table": "insight.commits",
        "fields": [{ "agg": "count", "type": "int", "as_name": "rows" }],
        "group_by": [],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("the query compiles: {error}"));

    assert!(
        compiled.sql.contains("count() AS `rows`"),
        "{}",
        compiled.sql
    );
}

#[test]
fn counting_one_column_still_names_it() {
    let metric = query(json!({
        "table": "events",
        "fields": [{ "agg": "count", "column": "author", "type": "string", "as_name": "n" }],
        "group_by": [],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("the query compiles: {error}"));

    assert!(
        compiled.sql.contains("count(`author`) AS `n`"),
        "{}",
        compiled.sql
    );
}

#[test]
fn an_aggregate_that_is_not_count_still_needs_a_source() {
    let metric = query(json!({
        "table": "events",
        "fields": [{ "agg": "sum", "type": "int", "as_name": "total" }],
        "group_by": [],
        "filters": []
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::FieldSource(_))
    ));
}

#[test]
fn a_table_written_with_its_database_is_read_as_both() {
    let metric = query(json!({
        "table": "insight.commits",
        "fields": [{ "column": "sha", "type": "string", "as_name": "sha" }],
        "group_by": [],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("the query compiles: {error}"));

    assert!(
        compiled.sql.contains("FROM `insight`.`commits`"),
        "{}",
        compiled.sql
    );
    assert_eq!(metric.database(), Some("insight"));
}

#[test]
fn a_database_field_wins_over_a_qualified_table() {
    let metric = query(json!({
        "database": "silver",
        "table": "class_git_commits",
        "fields": [{ "column": "sha", "type": "string", "as_name": "sha" }],
        "group_by": [],
        "filters": []
    }));

    assert_eq!(metric.database(), Some("silver"));
    assert!(
        metric
            .compile(&people())
            .unwrap_or_else(|error| panic!("the query compiles: {error}"))
            .sql
            .contains("FROM `silver`.`class_git_commits`")
    );
}

#[test]
fn a_table_with_two_dots_is_still_refused() {
    let metric = query(json!({
        "table": "a.b.c",
        "fields": [{ "column": "x", "type": "string", "as_name": "x" }],
        "group_by": [],
        "filters": []
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::Identifier(_))
    ));
}

#[test]
fn a_metric_with_no_fields_is_refused() {
    let metric = query(json!({
        "table": "events", "fields": [], "group_by": [], "filters": []
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::NoFields)
    ));
}

#[test]
fn numeric_filters_bind_the_numeric_value_not_its_json_encoding() {
    let metric = query(json!({
        "table": "events",
        "fields": [{ "json": "lines", "type": "int", "as_name": "lines" }],
        "group_by": [],
        "filters": [
            { "json": "lines", "type": "int", "op": "gt", "value": 5 }
        ]
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert_eq!(compiled.binds, vec!["5".to_owned()]);
}

#[test]
fn a_filter_value_that_does_not_match_its_declared_type_is_refused() {
    let metric = query(json!({
        "table": "events",
        "fields": [{ "json": "lines", "type": "int", "as_name": "lines" }],
        "group_by": [],
        "filters": [
            { "json": "lines", "type": "int", "op": "gt", "value": "not-a-number" }
        ]
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::FilterValue(_))
    ));
}

#[test]
fn an_in_filter_keeps_the_rows_whose_value_is_one_of_a_list() {
    let metric = query(json!({
        "table": "events",
        "fields": [{ "agg": "count", "type": "int", "as_name": "total" }],
        "filters": [
            { "column": "author", "type": "string", "op": "in", "value": ["bot-a", "bot-b"] },
            { "column": "lines", "type": "int", "op": "in", "value": [-1, 2] },
            { "column": "ratio", "type": "float", "op": "in", "value": [1.5] }
        ]
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .contains("WHERE `author` IN ? AND `lines` IN ? AND `ratio` IN ?"),
        "{}",
        compiled.sql
    );
    assert_eq!(
        compiled.binds,
        vec![
            "[bot-a, bot-b]".to_owned(),
            "[-1, 2]".to_owned(),
            "[1.5]".to_owned()
        ]
    );
}

#[test]
fn an_in_filter_needs_a_list_of_values_of_its_type() {
    for value in [json!([]), json!("bot-a"), json!(["bot-a", 7])] {
        let metric = query(json!({
            "table": "events",
            "fields": [{ "agg": "count", "type": "int", "as_name": "total" }],
            "filters": [{ "column": "author", "type": "string", "op": "in", "value": value }]
        }));

        assert!(
            matches!(
                metric.compile(&people()),
                Err(MetricQueryError::FilterValue(_))
            ),
            "should refuse: {value}"
        );
    }
}

#[test]
fn coerces_string_typed_clickhouse_numbers_to_json_numbers() {
    let cases = [
        ("a 64-bit count", json!("132"), FieldType::Int, json!(132)),
        ("a negative sum", json!("-7"), FieldType::Int, json!(-7)),
        (
            "a sum above i64::MAX",
            json!("9223372036854775808"),
            FieldType::Int,
            json!(9_223_372_036_854_775_808_u64),
        ),
        (
            "u64::MAX",
            json!("18446744073709551615"),
            FieldType::Int,
            json!(u64::MAX),
        ),
        ("a float", json!("12.5"), FieldType::Float, json!(12.5)),
        (
            "text under an int type",
            json!("n/a"),
            FieldType::Int,
            json!("n/a"),
        ),
        (
            "a date",
            json!("2026-09-01"),
            FieldType::String,
            json!("2026-09-01"),
        ),
        ("a number already", json!(5), FieldType::String, json!(5)),
    ];

    for (case, value, field_type, expected) in cases {
        assert_eq!(
            coerce_value(value, field_type),
            expected,
            "should coerce: {case}"
        );
    }
}

#[test]
fn a_count_is_typed_as_a_whole_number_whatever_its_field_declares() {
    let metric = query(json!({
        "table": "events",
        "fields": [
            { "agg": "count", "type": "string", "as_name": "total" },
            { "agg": "count", "column": "actor", "type": "string", "as_name": "actors" }
        ],
        "group_by": [],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("the query compiles: {error}"));

    for column in ["total", "actors"] {
        let field_type = compiled.column_types[column];
        assert_eq!(field_type, FieldType::Int, "{column}");
        assert_eq!(
            coerce_value(json!("12"), field_type),
            json!(12),
            "a quoted count leaves as a number: {column}"
        );
    }
}

#[test]
fn column_types_number_exactly_the_columns_column_kinds_calls_numbers() {
    let metric = query(json!({
        "table": "events",
        "fields": [
            { "agg": "count", "type": "string", "as_name": "counted_text" },
            { "agg": "count", "column": "n", "type": "int", "as_name": "counted_int" },
            { "agg": "sum", "column": "n", "type": "string", "as_name": "summed_text" },
            { "agg": "sum", "column": "n", "type": "int", "as_name": "summed_int" },
            { "agg": "sum", "column": "n", "type": "float", "as_name": "summed_float" },
            { "agg": "avg", "column": "n", "type": "int", "as_name": "averaged" },
            { "agg": "min", "column": "n", "type": "string", "as_name": "smallest_text" },
            { "agg": "max", "column": "n", "type": "int", "as_name": "largest_int" },
            { "agg": "count_distinct", "column": "n", "type": "string", "as_name": "distinct_text" },
            { "divide": ["summed_int", "counted_int"], "type": "int", "as_name": "rate" }
        ],
        "group_by": [],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("the query compiles: {error}"));
    let kinds = metric.column_kinds(None, false);

    assert_eq!(kinds.len(), 10);
    for (name, kind) in kinds {
        let field_type = compiled.column_types[name.as_str()];
        let numeric = matches!(field_type, FieldType::Int | FieldType::Float);
        assert_eq!(
            kind == ColumnKind::Number,
            numeric,
            "should agree on `{name}`: kind {kind:?}, type {field_type:?}"
        );
    }
}

#[test]
fn group_by_must_reference_a_selected_field() {
    let metric = query(json!({
        "table": "events",
        "fields": [{ "json": "day", "type": "string", "as_name": "day" }],
        "group_by": ["not_selected"],
        "filters": []
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::GroupBy(_))
    ));
}

#[test]
fn a_database_qualifies_the_table() {
    let metric = query(json!({
        "database": "silver",
        "table": "git_commits",
        "fields": [{ "column": "author", "type": "string", "as_name": "author" }]
    }));

    assert_eq!(metric.database(), Some("silver"));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled.sql.contains("FROM `silver`.`git_commits`"),
        "{}",
        compiled.sql
    );
}

#[test]
fn a_query_without_a_database_still_reads_the_bare_table() {
    let metric = query(json!({
        "table": "events",
        "fields": [{ "json": "day", "type": "string", "as_name": "day" }]
    }));

    assert_eq!(metric.database(), None);

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(compiled.sql.contains("FROM `events`"), "{}", compiled.sql);
}

#[test]
fn a_field_naming_a_column_reads_it_without_json_extraction() {
    let metric = query(json!({
        "database": "silver",
        "table": "git_commits",
        "fields": [{ "column": "lines_changed", "type": "int", "as_name": "lines" }]
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled.sql.contains("`lines_changed` AS `lines`"),
        "{}",
        compiled.sql
    );
    assert!(!compiled.sql.contains("JSONExtract"), "{}", compiled.sql);
}

#[test]
fn an_aggregate_wraps_a_column_as_it_wraps_an_extraction() {
    let metric = query(json!({
        "database": "silver",
        "table": "git_commits",
        "fields": [
            { "column": "lines_changed", "type": "int", "agg": "sum", "as_name": "total" }
        ]
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled.sql.contains("sum(`lines_changed`) AS `total`"),
        "{}",
        compiled.sql
    );
}

#[test]
fn a_filter_on_a_column_compares_it_and_still_binds_the_value() {
    let metric = query(json!({
        "database": "silver",
        "table": "git_commits",
        "fields": [{ "column": "author", "type": "string", "as_name": "author" }],
        "filters": [
            { "column": "event", "type": "string", "op": "eq", "value": "commit" }
        ]
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled.sql.contains("WHERE `event` = ?"),
        "{}",
        compiled.sql
    );
    assert_eq!(compiled.binds, vec!["commit".to_owned()]);
}

#[test]
fn a_where_over_a_plain_column_is_refused() {
    let metric = query(json!({
        "table": "project_items",
        "fields": [{
            "column": "milestone_title",
            "type": "string",
            "as_name": "milestone",
            "where": { "json": "field.name", "type": "string", "op": "eq", "value": "Status" }
        }]
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::Selector(name)) if name == "milestone"
    ));
}

#[test]
fn a_field_naming_neither_a_json_key_nor_a_column_is_refused() {
    let metric = query(json!({
        "table": "git_commits",
        "fields": [{ "type": "int", "as_name": "lines" }]
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::FieldSource(_))
    ));
}

#[test]
fn a_filter_naming_neither_a_json_key_nor_a_column_is_refused() {
    let metric = query(json!({
        "table": "git_commits",
        "fields": [{ "column": "author", "type": "string", "as_name": "author" }],
        "filters": [{ "type": "string", "op": "eq", "value": "commit" }]
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::FieldSource(_))
    ));
}

#[test]
fn a_database_outside_the_identifier_charset_is_refused() {
    let metric = query(json!({
        "database": "silver`; DROP TABLE git_commits; --",
        "table": "git_commits",
        "fields": [{ "json": "author", "type": "string", "as_name": "author" }]
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::Identifier(_))
    ));
}
#[test]
fn a_json_field_reads_the_payload_column_it_names() {
    let metric = query(json!({
        "table": "project_items",
        "fields": [
            { "column": "field_values_json", "json": "status", "type": "string", "as_name": "status" }
        ],
        "group_by": [],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .contains("JSONExtractString(`field_values_json`, 'status')"),
        "{}",
        compiled.sql
    );
}

#[test]
fn a_dotted_json_path_reads_a_nested_key() {
    let metric = query(json!({
        "table": "events",
        "fields": [
            { "json": "field.name", "type": "string", "as_name": "field_name" }
        ],
        "group_by": [],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .contains("JSONExtractString(raw_data, 'field', 'name')"),
        "{}",
        compiled.sql
    );
}

#[test]
fn a_where_picks_the_one_array_element_the_field_means() {
    let metric = query(json!({
        "table": "project_items",
        "fields": [{
            "column": "field_values_json",
            "json": "name",
            "type": "string",
            "as_name": "status",
            "where": { "json": "field.name", "type": "string", "op": "eq", "value": "Status" }
        }],
        "group_by": [],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled.sql.contains(
            "JSONExtractString(arrayFirst(x -> JSONExtractString(x, 'field', 'name') = ?, \
             JSONExtractArrayRaw(ifNull(`field_values_json`, ''))), 'name')"
        ),
        "{}",
        compiled.sql
    );
    assert_eq!(compiled.binds, vec!["Status".to_owned()]);
}

#[test]
fn a_json_key_may_hold_the_spaces_and_sigils_a_payload_names_it_with() {
    let metric = query(json!({
        "table": "launches",
        "fields": [
            { "json": "environment.Region Name", "type": "string", "as_name": "region" },
            { "json": "$type", "type": "string", "as_name": "kind" }
        ],
        "group_by": ["region", "kind"],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .contains("JSONExtractString(raw_data, 'environment', 'Region Name')"),
        "{}",
        compiled.sql
    );
    assert!(
        compiled
            .sql
            .contains("JSONExtractString(raw_data, '$type')"),
        "{}",
        compiled.sql
    );
}

#[test]
fn a_json_key_cannot_break_out_of_the_literal_that_carries_it() {
    let metric = query(json!({
        "table": "events",
        "fields": [
            { "json": "field.name'); DROP TABLE events; --", "type": "string", "as_name": "bad" }
        ],
        "group_by": [],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .contains(r"JSONExtractString(raw_data, 'field', 'name\'); DROP TABLE events; --')"),
        "{}",
        compiled.sql
    );
}

#[test]
fn a_json_key_holding_a_placeholder_does_not_consume_a_bind() {
    let metric = query(json!({
        "table": "events",
        "fields": [{ "json": "who?", "type": "string", "as_name": "who" }],
        "group_by": ["who"],
        "filters": [{ "json": "state", "type": "string", "op": "eq", "value": "open" }]
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .contains("JSONExtractString(raw_data, 'who??')"),
        "{}",
        compiled.sql
    );
    assert_eq!(compiled.binds, vec!["open".to_owned()]);
}

#[test]
fn a_json_key_longer_than_the_cap_is_refused() {
    let metric = query(json!({
        "table": "events",
        "fields": [
            { "json": "a".repeat(MAX_IDENTIFIER_CHARS + 1), "type": "string", "as_name": "bad" }
        ],
        "group_by": [],
        "filters": []
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::JsonKey(_))
    ));
}

#[test]
fn an_empty_json_key_is_refused() {
    let metric = query(json!({
        "table": "events",
        "fields": [{ "json": "field..name", "type": "string", "as_name": "bad" }],
        "group_by": [],
        "filters": []
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::JsonKey(_))
    ));
}

fn paged(value: serde_json::Value) -> CompiledQuery {
    query(value)
        .compile_paged(
            &people(),
            &crate::v3::domain::query::time_window::Window::legacy(),
            TableEngine::Other,
            None,
            &[],
        )
        .unwrap_or_else(|error| panic!("compiles paged: {error}"))
}

#[test]
fn a_paged_read_of_a_metric_with_no_limit_of_its_own_is_neither_ordered_nor_cut() {
    let compiled = paged(json!({
        "table": "events",
        "fields": [
            { "column": "day", "type": "string", "as_name": "day" },
            { "column": "lines", "type": "int", "agg": "sum", "as_name": "total" }
        ],
        "group_by": ["day"]
    }));

    assert!(!compiled.sql.contains(" ORDER BY "), "{}", compiled.sql);
    assert!(!compiled.sql.contains(" LIMIT "), "{}", compiled.sql);
}

#[test]
fn a_paged_read_keeps_an_authored_limit_behind_a_total_order() {
    let compiled = paged(json!({
        "table": "events",
        "fields": [
            { "column": "day", "type": "string", "as_name": "day" },
            { "column": "author", "type": "string", "as_name": "author" },
            { "column": "lines", "type": "int", "agg": "sum", "as_name": "total" }
        ],
        "group_by": ["day", "author"],
        "order_by": { "field": "total", "direction": "desc" },
        "limit": 50
    }));

    assert!(
        compiled
            .sql
            .ends_with(" ORDER BY `total` DESC, `day`, `author` LIMIT 50"),
        "{}",
        compiled.sql
    );

    let grouped_only = paged(json!({
        "table": "events",
        "fields": [
            { "column": "day", "type": "string", "as_name": "day" },
            { "column": "lines", "type": "int", "agg": "sum", "as_name": "total" }
        ],
        "group_by": ["day"],
        "limit": 50
    }));

    assert!(
        grouped_only
            .sql
            .ends_with(" GROUP BY `day` ORDER BY `day`, `total` LIMIT 50"),
        "{}",
        grouped_only.sql
    );
}

#[test]
fn a_whole_read_is_cut_and_ordered_as_it_always_was() {
    let compiled = query(json!({
        "table": "events",
        "fields": [
            { "column": "day", "type": "string", "as_name": "day" },
            { "column": "lines", "type": "int", "agg": "sum", "as_name": "total" }
        ],
        "group_by": ["day"]
    }))
    .compile(&people())
    .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .ends_with(" GROUP BY `day` ORDER BY `day` LIMIT 1000"),
        "{}",
        compiled.sql
    );
}

#[test]
fn column_kinds_follow_what_each_column_holds() {
    let declaration: crate::v3::domain::kinds::dataset::declaration::Declaration =
        serde_json::from_value(json!({
            "title": "Commits",
            "fields": [
                { "name": "day", "path": "day", "type": "string" },
                { "name": "at", "path": "at", "type": "datetime", "default_clock": true },
                { "name": "lines", "path": "lines", "type": "int" }
            ]
        }))
        .unwrap_or_else(|error| panic!("the declaration parses: {error}"));
    let metric = query(json!({
        "dataset": "commits",
        "fields": [
            { "field": "day", "type": "string", "as_name": "day" },
            { "field": "at", "type": "string", "as_name": "at" },
            { "field": "lines", "type": "int", "as_name": "lines" },
            { "agg": "count", "type": "int", "as_name": "total" },
            { "field": "lines", "type": "int", "agg": "max", "as_name": "most" },
            { "divide": ["lines", "total"], "type": "float", "as_name": "share" }
        ],
        "group_by": ["day", "at", "lines"]
    }));

    let kinds = metric.column_kinds(Some(&declaration), true);

    assert_eq!(
        kinds,
        vec![
            ("bucket".to_owned(), ColumnKind::Date),
            ("day".to_owned(), ColumnKind::Text),
            ("at".to_owned(), ColumnKind::Date),
            ("lines".to_owned(), ColumnKind::Number),
            ("total".to_owned(), ColumnKind::Number),
            ("most".to_owned(), ColumnKind::Number),
            ("share".to_owned(), ColumnKind::Number),
        ]
    );

    let over_table = query(json!({
        "table": "events",
        "fields": [
            { "column": "repo", "type": "string", "as_name": "repo" },
            { "column": "lines", "type": "float", "as_name": "lines" }
        ]
    }));

    assert_eq!(
        over_table.column_kinds(None, false),
        vec![
            ("repo".to_owned(), ColumnKind::Text),
            ("lines".to_owned(), ColumnKind::Number),
        ]
    );
}

#[test]
fn a_paged_plain_read_over_a_dataset_carries_the_records_id_beside_the_columns() {
    let declaration: crate::v3::domain::kinds::dataset::declaration::Declaration =
        serde_json::from_value(json!({
            "title": "Commits",
            "fields": [{ "name": "author", "path": "author", "type": "string" }]
        }))
        .unwrap_or_else(|error| panic!("the declaration parses: {error}"));
    let over = over::Over {
        declaration: &declaration,
        database: "insight_datasets",
        table: "ds_commits_1",
    };
    let plain = query(json!({
        "dataset": "commits",
        "fields": [{ "field": "author", "type": "string", "as_name": "author" }]
    }));
    let grouped = query(json!({
        "dataset": "commits",
        "fields": [
            { "field": "author", "type": "string", "as_name": "author" },
            { "agg": "count", "type": "int", "as_name": "total" }
        ],
        "group_by": ["author"]
    }));

    let paged = plain
        .compile_paged(
            &people(),
            &Window::legacy(),
            TableEngine::Other,
            Some(over),
            &[],
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"));
    assert!(
        paged.sql.contains(", `id` AS `__drilldown_record` FROM"),
        "{}",
        paged.sql
    );
    assert_eq!(paged.identity(), &RowIdentity::Record);

    let whole = plain
        .compile_over(&people(), &Window::legacy(), over)
        .unwrap_or_else(|error| panic!("compiles: {error}"));
    assert!(!whole.sql.contains("__drilldown_record"), "{}", whole.sql);

    let paged_grouped = grouped
        .compile_paged(
            &people(),
            &Window::legacy(),
            TableEngine::Other,
            Some(over),
            &[],
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"));
    assert_eq!(paged_grouped.identity(), &RowIdentity::Unkeyed);
}

#[test]
fn an_authored_limit_over_a_dataset_cuts_behind_the_records_id() {
    let declaration: crate::v3::domain::kinds::dataset::declaration::Declaration =
        serde_json::from_value(json!({
            "title": "Commits",
            "fields": [{ "name": "author", "path": "author", "type": "string" }]
        }))
        .unwrap_or_else(|error| panic!("the declaration parses: {error}"));
    let over = over::Over {
        declaration: &declaration,
        database: "insight_datasets",
        table: "ds_commits_1",
    };
    let top = query(json!({
        "dataset": "commits",
        "fields": [{ "field": "author", "type": "string", "as_name": "author" }],
        "limit": 50
    }));

    let paged = top
        .compile_paged(
            &people(),
            &Window::legacy(),
            TableEngine::Other,
            Some(over),
            &[],
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        paged
            .sql
            .ends_with(" ORDER BY `author`, `__drilldown_record` LIMIT 50"),
        "{}",
        paged.sql
    );
}

#[test]
fn an_authored_limit_over_a_table_orders_by_its_columns_and_never_by_the_twin_number() {
    let compiled = paged(json!({
        "table": "events",
        "fields": [
            { "column": "day", "type": "string", "as_name": "day" },
            { "column": "lines", "type": "int", "as_name": "total" }
        ],
        "limit": 50
    }));

    assert!(matches!(compiled.identity(), RowIdentity::Numbered { .. }));
    assert!(
        compiled.sql.ends_with(" ORDER BY `day`, `total` LIMIT 50"),
        "{}",
        compiled.sql
    );
    assert!(
        !compiled.sql.contains("__drilldown_twin"),
        "{}",
        compiled.sql
    );
}

#[test]
fn over_a_dataset_column_types_follow_the_declaration_as_column_kinds_do() {
    let declaration: crate::v3::domain::kinds::dataset::declaration::Declaration =
        serde_json::from_value(json!({
            "title": "Changes",
            "fields": [
                { "name": "lines", "path": "lines", "type": "int" },
                { "name": "ratio", "path": "ratio", "type": "float" },
                { "name": "team", "path": "team", "type": "string" },
                { "name": "merged", "path": "merged", "type": "bool" }
            ]
        }))
        .unwrap_or_else(|error| panic!("the declaration parses: {error}"));
    let over = over::Over {
        declaration: &declaration,
        database: "insight_datasets",
        table: "ds_changes_1",
    };
    let metric = query(json!({
        "dataset": "changes",
        "fields": [
            { "field": "lines", "type": "string", "as_name": "lines" },
            { "field": "ratio", "type": "string", "as_name": "ratio" },
            { "field": "team", "type": "int", "as_name": "team" },
            { "field": "merged", "type": "float", "as_name": "merged" },
            { "agg": "max", "field": "lines", "type": "string", "as_name": "most_lines" }
        ],
        "group_by": ["lines", "ratio", "team", "merged"]
    }));

    let compiled = metric
        .compile_over(&people(), &Window::legacy(), over)
        .unwrap_or_else(|error| panic!("compiles: {error}"));
    let kinds = metric.column_kinds(Some(&declaration), false);

    assert_eq!(kinds.len(), 5);
    for (name, kind) in kinds {
        let field_type = compiled.column_types[name.as_str()];
        let numeric = matches!(field_type, FieldType::Int | FieldType::Float);
        assert_eq!(
            kind == ColumnKind::Number,
            numeric,
            "should agree on `{name}`: kind {kind:?}, type {field_type:?}"
        );
    }
    assert_eq!(
        coerce_value(json!("5"), compiled.column_types["lines"]),
        json!(5),
        "a quoted Int64 from a declared int arrives as a number"
    );
}

fn person(seed: u128) -> crate::v3::domain::access::PersonId {
    crate::v3::domain::access::PersonId::new(uuid::Uuid::from_u128(seed))
}

fn personal_metric(
    person_field: &str,
    value_field: &str,
) -> crate::v3::domain::personal::PersonalSettings {
    serde_json::from_value(json!({
        "person_field": person_field,
        "value_field": value_field,
        "unit": null,
        "format": "number",
        "direction": "higher_is_better",
        "description": "Lines merged in the period"
    }))
    .unwrap_or_else(|error| panic!("the settings parse: {error}"))
}

fn merged_lines() -> MetricQuery {
    query(json!({
        "table": "silver.class_git_pull_requests",
        "time": { "column": "merged_at", "type": "datetime" },
        "fields": [
            { "column": "author_email", "type": "string", "as_name": "author", "person": "email" },
            { "column": "lines", "type": "int", "agg": "sum", "as_name": "lines",
              "when": [{ "column": "kind", "type": "string", "op": "eq", "value": "code" }] },
            { "agg": "count", "type": "int", "as_name": "merged" }
        ],
        "group_by": ["author"],
        "filters": [{ "column": "state", "type": "string", "op": "eq", "value": "MERGED" }]
    }))
}

fn september_week() -> Window {
    window("2026-09-01/2026-09-08", false)
}

fn after_the_people(sql: &str) -> &str {
    sql.rsplit_once(") SELECT ")
        .map_or(sql, |(_, selected)| selected)
}

#[test]
fn personal_values_read_only_the_fields_the_value_needs_and_no_limit() {
    let compiled = merged_lines()
        .personal_values(
            &personal_metric("author", "lines"),
            &[person(1), person(2)],
            &september_week(),
            &people(),
            TableEngine::Other,
            None,
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(!compiled.sql.contains("AS `author`"), "{}", compiled.sql);
    assert!(!compiled.sql.contains("AS `merged`"), "{}", compiled.sql);
    assert!(!compiled.sql.contains(" LIMIT "), "{}", compiled.sql);
}

#[test]
fn personal_values_bind_the_person_ids() {
    let compiled = merged_lines()
        .personal_values(
            &personal_metric("author", "lines"),
            &[person(1), person(2)],
            &september_week(),
            &people(),
            TableEngine::Other,
            None,
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    for asked in [person(1), person(2)] {
        let id = asked.to_string();

        assert!(!compiled.sql.contains(&id), "{}", compiled.sql);
        assert!(
            compiled.binds.iter().any(|bind| *bind == id),
            "{:?}",
            compiled.binds
        );
    }
}

#[test]
fn personal_values_need_a_person() {
    let refusal = merged_lines().personal_values(
        &personal_metric("author", "lines"),
        &[],
        &september_week(),
        &people(),
        TableEngine::Other,
        None,
    );

    assert!(
        matches!(refusal, Err(MetricQueryError::NoPersons)),
        "{refusal:?}"
    );
}

#[test]
fn personal_values_refuse_settings_the_metric_does_not_carry() {
    let refusal = merged_lines().team_value(
        &personal_metric("lines", "merged"),
        &[person(1)],
        &september_week(),
        &people(),
        TableEngine::Other,
        None,
    );

    assert!(
        matches!(refusal, Err(MetricQueryError::Personal(_))),
        "{refusal:?}"
    );
}

#[test]
fn personal_values_keep_the_maximum_range() {
    let metric = query(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "max_range": "P30D",
        "fields": [
            { "column": "author_email", "type": "string", "as_name": "author", "person": "email" },
            { "agg": "count", "type": "int", "as_name": "total" }
        ],
        "group_by": ["author"]
    }));

    let refusal = metric.personal_values(
        &personal_metric("author", "total"),
        &[person(1)],
        &window("P1Y", false),
        &people(),
        TableEngine::Other,
        None,
    );

    assert!(
        matches!(refusal, Err(MetricQueryError::RangeExceedsMaximum(_))),
        "{refusal:?}"
    );
}

#[test]
fn personal_values_read_the_final_rows_of_a_replacing_table() {
    let compiled = merged_lines()
        .personal_values(
            &personal_metric("author", "lines"),
            &[person(1)],
            &september_week(),
            &people(),
            TableEngine::ReplacingMergeTree,
            None,
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .contains("FROM (SELECT * FROM `silver`.`class_git_pull_requests` FINAL WHERE `insight_tenant_id` = '7e570000-0000-4000-8000-000000000001' SETTINGS asterisk_include_materialized_columns = 1, asterisk_include_alias_columns = 1) AS `__f` LEFT JOIN"),
        "{}",
        compiled.sql
    );
}

fn reviews_declaration() -> crate::v3::domain::kinds::dataset::declaration::Declaration {
    serde_json::from_value(json!({
        "title": "Reviews",
        "fields": [
            { "name": "reviewer", "path": "reviewer", "type": "string", "person": "email" },
            { "name": "comments", "path": "comments", "type": "int" },
            { "name": "reviewed_at", "path": "reviewed_at", "type": "datetime",
              "default_clock": true }
        ]
    }))
    .unwrap_or_else(|error| panic!("the declaration parses: {error}"))
}

fn comments_by_reviewer() -> MetricQuery {
    query(json!({
        "dataset": "reviews",
        "fields": [
            { "field": "reviewer", "type": "string", "as_name": "reviewer" },
            { "field": "comments", "type": "int", "agg": "sum", "as_name": "comments" }
        ],
        "group_by": ["reviewer"]
    }))
}

#[test]
fn personal_records_of_a_ratio_with_a_side_that_reads_every_row_keep_every_row() {
    let metric = query(json!({
        "database": "insight",
        "table": "ci_metric_observations",
        "time": { "column": "observed_at", "type": "datetime" },
        "fields": [
            { "column": "author_email", "type": "string", "as_name": "author", "person": "email" },
            { "column": "value", "type": "int", "agg": "sum", "as_name": "passed",
              "when": [{ "column": "measure_key", "type": "string", "op": "eq",
                         "value": "gate_passed" }] },
            { "agg": "count", "type": "int", "as_name": "observations" },
            { "divide": ["passed", "observations"], "type": "float", "as_name": "per_observation" }
        ],
        "group_by": ["author"],
        "filters": [{ "column": "branch", "type": "string", "op": "eq", "value": "main" }]
    }));

    let compiled = metric
        .personal_records(
            &PersonalRead {
                settings: &personal_metric("author", "per_observation"),
                person: person(1),
                window: &september_week(),
                keys: &RecordKeys::default(),
            },
            &people(),
            TableEngine::Other,
            None,
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .ends_with(" AND `__f`.`branch` = ? AND `__p0`.`person_id` = ?"),
        "{}",
        compiled.sql
    );
    assert!(!compiled.sql.contains("measure_key"), "{}", compiled.sql);
}

#[test]
fn personal_records_carry_the_identity_drilldown_pages_by() {
    let over_a_table = merged_lines()
        .personal_records(
            &PersonalRead {
                settings: &personal_metric("author", "lines"),
                person: person(1),
                window: &september_week(),
                keys: &RecordKeys::default(),
            },
            &people(),
            TableEngine::Other,
            None,
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert_eq!(
        over_a_table.identity(),
        &RowIdentity::Numbered {
            carried: Vec::new()
        }
    );

    let declaration = reviews_declaration();
    let over = over::Over {
        declaration: &declaration,
        database: "insight_datasets",
        table: "ds_reviews_1",
    };
    let over_a_dataset = comments_by_reviewer()
        .personal_records(
            &PersonalRead {
                settings: &personal_metric("reviewer", "comments"),
                person: person(1),
                window: &september_week(),
                keys: &RecordKeys::default(),
            },
            &people(),
            TableEngine::Other,
            Some(over),
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert_eq!(over_a_dataset.identity(), &RowIdentity::Record);
    assert!(
        over_a_dataset
            .sql
            .contains("`__f`.`id` AS `__drilldown_record` FROM"),
        "{}",
        over_a_dataset.sql
    );
}

#[test]
fn personal_record_kinds_name_the_columns_the_records_select() {
    let declaration = reviews_declaration();

    assert_eq!(
        merged_lines().personal_record_kinds(
            &personal_metric("author", "lines"),
            None,
            &RecordKeys::default()
        ),
        vec![
            (RECORD_TIME_COLUMN.to_owned(), ColumnKind::Date),
            ("author".to_owned(), ColumnKind::Text),
            ("lines".to_owned(), ColumnKind::Number),
        ]
    );
    assert_eq!(
        comments_by_reviewer().personal_record_kinds(
            &personal_metric("reviewer", "comments"),
            Some(&declaration),
            &RecordKeys::default()
        ),
        vec![
            (RECORD_TIME_COLUMN.to_owned(), ColumnKind::Date),
            ("reviewer".to_owned(), ColumnKind::Text),
            ("comments".to_owned(), ColumnKind::Number),
        ]
    );
}

fn listed(
    person_field: &str,
    value_field: &str,
    columns: serde_json::Value,
) -> crate::v3::domain::personal::PersonalSettings {
    let mut settings = serde_json::to_value(personal_metric(person_field, value_field))
        .unwrap_or_else(|error| panic!("the settings write: {error}"));
    settings["record_columns"] = columns;

    serde_json::from_value(settings).unwrap_or_else(|error| panic!("the settings parse: {error}"))
}

fn titled_and_branched() -> serde_json::Value {
    json!([
        { "key": "title", "column": "title", "type": "string", "label": "Title" },
        { "key": "branch", "column": "destination_branch", "type": "string",
          "label": "Target branch" }
    ])
}

fn pull_request_keys() -> RecordKeys {
    RecordKeys {
        carried: Vec::new(),
        named: Some(RecordName {
            column: "pr_number",
            as_name: "pull_request",
        }),
    }
}

fn listed_records(
    metric: &MetricQuery,
    settings: &crate::v3::domain::personal::PersonalSettings,
    keys: &RecordKeys,
    over: Option<over::Over<'_>>,
) -> CompiledQuery {
    metric
        .personal_records(
            &PersonalRead {
                settings,
                person: person(1),
                window: &september_week(),
                keys,
            },
            &people(),
            TableEngine::Other,
            over,
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"))
}

fn label_texts(labels: &BTreeMap<String, FieldLabel>) -> Vec<(&str, &str)> {
    labels
        .iter()
        .map(|(key, label)| (key.as_str(), label.as_str()))
        .collect()
}

#[test]
fn personal_records_with_record_columns_select_the_reference_those_columns_and_the_time() {
    let settings = listed("author", "lines", titled_and_branched());

    let compiled = listed_records(&merged_lines(), &settings, &pull_request_keys(), None);

    let selected = after_the_people(&compiled.sql);
    let at = |alias: &str| {
        selected
            .find(&format!("AS `{alias}`"))
            .unwrap_or_else(|| panic!("should select `{alias}`: {selected}"))
    };
    assert!(
        selected.starts_with("toString(`__f`.`pr_number`) AS `ref`, `__f`.`title` AS `title`, `__f`.`destination_branch` AS `branch`, "),
        "{selected}"
    );
    assert!(at("branch") < at("time"), "{selected}");
    for body in ["author", "lines", "merged"] {
        assert!(
            !selected.contains(&format!("AS `{body}`")),
            "should not show the metric field `{body}`: {selected}"
        );
    }
    assert!(
        compiled
            .sql
            .ends_with(" AND `__f`.`state` = ? AND `__p0`.`person_id` = ? AND `__f`.`kind` = ?"),
        "should keep the person and the value conditions: {}",
        compiled.sql
    );
    assert!(compiled.sql.contains(" LEFT JOIN "), "{}", compiled.sql);
}

#[test]
fn personal_records_with_record_columns_show_the_day_of_the_record_time() {
    let listed = listed_records(
        &merged_lines(),
        &listed("author", "lines", titled_and_branched()),
        &RecordKeys::default(),
        None,
    );
    let own = listed_records(
        &merged_lines(),
        &personal_metric("author", "lines"),
        &RecordKeys::default(),
        None,
    );

    assert_eq!(listed.days(), [RECORD_TIME_COLUMN]);
    assert!(own.days().is_empty(), "{:?}", own.days());
}

#[test]
fn personal_records_with_an_empty_record_columns_list_show_the_reference_and_the_date() {
    let settings = listed("author", "lines", json!([]));

    let compiled = listed_records(&merged_lines(), &settings, &pull_request_keys(), None);

    let selected = after_the_people(&compiled.sql);
    assert!(
        selected.starts_with("toString(`__f`.`pr_number`) AS `ref`, "),
        "{selected}"
    );
    for body in ["author", "lines", "merged"] {
        assert!(
            !selected.contains(&format!("AS `{body}`")),
            "should not show the metric field `{body}`: {selected}"
        );
    }
    assert_eq!(compiled.days(), [RECORD_TIME_COLUMN]);
    assert_eq!(
        merged_lines().personal_record_kinds(&settings, None, &pull_request_keys()),
        vec![
            ("ref".to_owned(), ColumnKind::Text),
            (RECORD_TIME_COLUMN.to_owned(), ColumnKind::Date),
        ]
    );
    assert_eq!(
        label_texts(&merged_lines().personal_record_labels(&settings, &pull_request_keys())),
        [("ref", "Ref"), ("time", "Date")]
    );
}

#[test]
fn personal_record_kinds_and_labels_follow_the_record_columns() {
    let settings = listed("author", "lines", titled_and_branched());

    assert_eq!(
        merged_lines().personal_record_kinds(&settings, None, &pull_request_keys()),
        vec![
            ("ref".to_owned(), ColumnKind::Text),
            ("title".to_owned(), ColumnKind::Text),
            ("branch".to_owned(), ColumnKind::Text),
            (RECORD_TIME_COLUMN.to_owned(), ColumnKind::Date),
        ]
    );
    assert_eq!(
        label_texts(&merged_lines().personal_record_labels(&settings, &pull_request_keys())),
        [
            ("branch", "Target branch"),
            ("ref", "Ref"),
            ("time", "Date"),
            ("title", "Title"),
        ]
    );
    assert_eq!(
        label_texts(&merged_lines().personal_record_labels(&settings, &RecordKeys::default())),
        [
            ("branch", "Target branch"),
            ("time", "Date"),
            ("title", "Title")
        ]
    );
}

#[test]
fn personal_records_with_no_record_columns_keep_the_metrics_own_labels() {
    let metric = query(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "fields": [
            { "column": "author_email", "type": "string", "as_name": "author", "person": "email",
              "label": "Author" },
            { "column": "lines", "type": "int", "agg": "sum", "as_name": "lines" }
        ],
        "group_by": ["author"]
    }));
    let settings = personal_metric("author", "lines");

    assert_eq!(
        label_texts(&metric.personal_record_labels(&settings, &pull_request_keys())),
        [("author", "Author")]
    );
}

#[test]
fn personal_records_with_record_columns_read_dataset_fields_through_the_declaration() {
    let declaration = reviews_declaration();
    let over = over::Over {
        declaration: &declaration,
        database: "insight_datasets",
        table: "ds_reviews_1",
    };
    let settings = listed(
        "reviewer",
        "comments",
        json!([{ "key": "left", "field": "comments", "type": "string", "label": "Comments" }]),
    );

    let compiled = listed_records(
        &comments_by_reviewer(),
        &settings,
        &RecordKeys::default(),
        Some(over),
    );

    let selected = after_the_people(&compiled.sql);
    assert!(selected.contains(" AS `left`"), "{selected}");
    assert!(!selected.contains(" AS `reviewer`"), "{selected}");
    assert_eq!(compiled.column_types["left"], FieldType::Int);
    assert_eq!(
        comments_by_reviewer().personal_record_kinds(
            &settings,
            Some(&declaration),
            &RecordKeys::default()
        ),
        vec![
            ("left".to_owned(), ColumnKind::Number),
            (RECORD_TIME_COLUMN.to_owned(), ColumnKind::Date),
        ]
    );
}

#[test]
fn personal_records_with_record_columns_show_a_listed_person_field_by_name() {
    let declaration = reviews_with_unassigned_reviewers();
    let over = over::Over {
        declaration: &declaration,
        database: "insight_datasets",
        table: "ds_reviews_1",
    };
    let settings = listed(
        "reviewer",
        "comments",
        json!([{ "key": "who", "field": "reviewer", "type": "string", "label": "Reviewer" }]),
    );

    let compiled = listed_records(
        &comments_by_reviewer(),
        &settings,
        &RecordKeys::default(),
        Some(over),
    );

    let selected = after_the_people(&compiled.sql);
    assert!(
        selected.starts_with(
            "coalesce(nullIf(`__p2`.`display_name`, ''), \
             ifNull(JSONExtract(`__f`.raw_data, 'reviewer', 'Nullable(String)'), 'Unassigned')) \
             AS `who`, "
        ),
        "{selected}"
    );
    assert!(
        selected.contains(" LEFT JOIN __people_by_email AS `__p2` ON `__p2`.`handle` = "),
        "{selected}"
    );
    assert_eq!(compiled.column_types["who"], FieldType::String);
    assert_eq!(
        comments_by_reviewer().personal_record_kinds(
            &settings,
            Some(&declaration),
            &RecordKeys::default()
        ),
        vec![
            ("who".to_owned(), ColumnKind::Text),
            (RECORD_TIME_COLUMN.to_owned(), ColumnKind::Date),
        ]
    );
}

#[test]
fn a_record_column_named_like_the_relation_keeps_the_reference_beside_it() {
    let settings = listed(
        "author",
        "lines",
        json!([{ "key": "pull_request", "column": "title", "type": "string", "label": "Title" }]),
    );

    let compiled = listed_records(&merged_lines(), &settings, &pull_request_keys(), None);

    let selected = after_the_people(&compiled.sql);
    assert!(
        selected
            .starts_with("toString(`__f`.`pr_number`) AS `ref`, `__f`.`title` AS `pull_request`, "),
        "{selected}"
    );
    assert_eq!(
        merged_lines().personal_record_kinds(&settings, None, &pull_request_keys()),
        vec![
            ("ref".to_owned(), ColumnKind::Text),
            ("pull_request".to_owned(), ColumnKind::Text),
            (RECORD_TIME_COLUMN.to_owned(), ColumnKind::Date),
        ]
    );
    assert_eq!(
        label_texts(&merged_lines().personal_record_labels(&settings, &pull_request_keys())),
        [("pull_request", "Title"), ("ref", "Ref"), ("time", "Date")]
    );
}

#[test]
fn personal_records_with_no_record_columns_name_the_reference_after_the_relation() {
    let compiled = listed_records(
        &merged_lines(),
        &personal_metric("author", "lines"),
        &pull_request_keys(),
        None,
    );

    let selected = after_the_people(&compiled.sql);
    assert!(
        selected.contains("toString(`__f`.`pr_number`) AS `pull_request`"),
        "{selected}"
    );
    assert!(!selected.contains("AS `ref`"), "{selected}");
}

#[test]
fn personal_records_with_record_columns_carry_no_unit_or_exact_of_the_metric() {
    let metric = query(json!({
        "table": "reviews",
        "time": { "column": "reviewed_at" },
        "fields": [
            { "column": "reviewer_email", "type": "string", "as_name": "reviewer",
              "person": "email" },
            { "column": "wait", "type": "float", "agg": "sum", "as_name": "wait",
              "unit": "h", "exact": true }
        ],
        "group_by": ["reviewer"]
    }));
    let settings = listed(
        "reviewer",
        "wait",
        json!([{ "key": "wait", "column": "title", "type": "string", "label": "Title" }]),
    );

    let compiled = listed_records(&metric, &settings, &RecordKeys::default(), None);

    assert!(compiled.units.is_empty(), "{:?}", compiled.units);
    assert!(compiled.exacts.is_empty(), "{:?}", compiled.exacts);
}

#[test]
fn personal_values_keep_nested_ratios_linear_in_size() {
    let mut fields = vec![
        json!({ "column": "author_email", "type": "string", "as_name": "author", "person": "email" }),
        json!({ "agg": "count", "type": "int", "as_name": "total" }),
    ];
    let mut previous = "total".to_owned();
    for index in 0..16 {
        let name = format!("rate_{index}");
        fields.push(json!({ "divide": [&previous, &previous], "type": "float", "as_name": name }));
        previous = name;
    }
    let metric = query(json!({ "table": "events", "fields": fields, "group_by": ["author"] }));

    let ordinary = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("{error}"));
    let result = metric
        .personal_values(
            &personal_metric("author", &previous),
            &[person(1)],
            &Window::legacy(),
            &people(),
            TableEngine::Other,
            None,
        )
        .unwrap_or_else(|error| panic!("{error}"));

    assert!(
        result.sql.len() < 100_000,
        "ordinary SQL: {} bytes; personal SQL: {} bytes",
        ordinary.sql.len(),
        result.sql.len()
    );
}

#[test]
fn personal_records_refuse_a_person_field_that_reads_no_column() {
    let metric = query(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "fields": [
            { "type": "string", "as_name": "author", "person": "email" },
            { "column": "lines", "type": "int", "agg": "sum", "as_name": "lines" }
        ],
        "group_by": ["author"]
    }));

    let refusal = metric.personal_records(
        &PersonalRead {
            settings: &personal_metric("author", "lines"),
            person: person(1),
            window: &september_week(),
            keys: &RecordKeys::default(),
        },
        &people(),
        TableEngine::Other,
        None,
    );

    assert!(
        matches!(refusal, Err(MetricQueryError::FieldSource(_))),
        "{refusal:?}"
    );
}

#[test]
fn a_duration_field_carries_its_unit_into_the_compiled_query() {
    let metric = query(json!({
        "table": "silver.runs",
        "fields": [
            { "column": "pipeline", "type": "string", "as_name": "pipeline" },
            { "column": "duration_s", "type": "int", "agg": "avg", "as_name": "average", "unit": "s" },
            { "column": "duration_s", "type": "int", "agg": "max", "as_name": "longest", "unit": "h" },
            { "agg": "count", "type": "int", "as_name": "runs" }
        ],
        "group_by": ["pipeline"]
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert_eq!(compiled.unit_of("average"), Some(Unit::Seconds));
    assert_eq!(compiled.unit_of("longest"), Some(Unit::Hours));
    assert_eq!(compiled.unit_of("runs"), None);
    assert_eq!(compiled.unit_of("pipeline"), None);
}

#[test]
fn every_unit_a_duration_is_read_in_parses_and_no_other() {
    for (said, unit) in [
        ("ms", Unit::Milliseconds),
        ("s", Unit::Seconds),
        ("min", Unit::Minutes),
        ("h", Unit::Hours),
        ("d", Unit::Days),
    ] {
        let parsed: Unit = serde_json::from_value(json!(said))
            .unwrap_or_else(|error| panic!("`{said}` parses: {error}"));
        assert_eq!(parsed, unit, "{said}");
        assert_eq!(unit.as_str(), said, "{said}");
    }

    for refused in ["sec", "week", "H", ""] {
        let parsed: Result<Unit, _> = serde_json::from_value(json!(refused));
        assert!(parsed.is_err(), "should refuse: {refused:?}");
    }
}

#[test]
fn a_field_that_is_not_a_number_cannot_carry_a_unit() {
    let refused = [
        json!({ "column": "pipeline", "type": "string", "as_name": "pipeline", "unit": "s" }),
        json!({ "column": "started", "type": "string", "agg": "max", "as_name": "latest", "unit": "d" }),
    ];

    for field in refused {
        let metric = query(json!({ "table": "silver.runs", "fields": [field.clone()] }));

        assert!(
            matches!(
                metric.compile(&people()),
                Err(MetricQueryError::UnitOnText(_))
            ),
            "should refuse: {field}"
        );
    }
}

#[test]
fn over_a_dataset_a_unit_follows_the_declared_type_of_the_field() {
    let declaration: crate::v3::domain::kinds::dataset::declaration::Declaration =
        serde_json::from_value(json!({
            "title": "Runs",
            "fields": [
                { "name": "seconds", "path": "seconds", "type": "int" },
                { "name": "started", "path": "started", "type": "datetime" }
            ]
        }))
        .unwrap_or_else(|error| panic!("the declaration parses: {error}"));
    let over = over::Over {
        declaration: &declaration,
        database: "insight_datasets",
        table: "ds_runs_1",
    };
    let numeric = query(json!({
        "dataset": "runs",
        "fields": [{ "field": "seconds", "type": "string", "as_name": "seconds", "unit": "s" }]
    }));
    let dated = query(json!({
        "dataset": "runs",
        "fields": [{ "field": "started", "type": "int", "as_name": "started", "unit": "s" }]
    }));

    let compiled = numeric
        .compile_over(&people(), &Window::legacy(), over)
        .unwrap_or_else(|error| panic!("a declared int takes a unit: {error}"));
    assert_eq!(compiled.unit_of("seconds"), Some(Unit::Seconds));
    assert!(matches!(
        dated.compile_over(&people(), &Window::legacy(), over),
        Err(MetricQueryError::UnitOnText(ref name)) if name == "started"
    ));
}

fn priced_runs() -> MetricQuery {
    query(json!({
        "table": "silver.runs",
        "time": { "column": "finished_at", "type": "datetime" },
        "fields": [
            { "column": "author_email", "type": "string", "as_name": "author", "person": "email" },
            { "column": "cost_cents", "type": "int", "agg": "sum", "as_name": "spend",
              "money": { "currency": "USD", "cents": true } },
            { "column": "cost", "type": "float", "agg": "avg", "as_name": "average",
              "money": { "currency": "EUR" } },
            { "agg": "count", "type": "int", "as_name": "runs" },
            { "divide": ["spend", "runs"], "type": "float", "as_name": "spend_per_run" }
        ],
        "group_by": ["author"]
    }))
}

#[test]
fn a_cents_field_answers_whole_units_of_its_currency_on_every_read() {
    let settings = personal_metric("author", "spend");
    let board = priced_runs()
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));
    let values = priced_runs()
        .personal_values(
            &settings,
            &[person(1)],
            &september_week(),
            &people(),
            TableEngine::Other,
            None,
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"));
    let records = priced_runs()
        .personal_records(
            &PersonalRead {
                settings: &settings,
                person: person(1),
                window: &september_week(),
                keys: &RecordKeys::default(),
            },
            &people(),
            TableEngine::Other,
            None,
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    for (read, compiled, value) in [
        ("board", &board, "spend"),
        ("personal value", &values, "value"),
        ("record", &records, "spend"),
    ] {
        let sql = &compiled.sql;
        assert!(
            sql.contains("`cost_cents`") && sql.contains(" / 100) AS `spend`"),
            "{read}: {sql}"
        );
        assert!(!sql.contains("/ 100) AS `average`"), "{read}: {sql}");
        assert_eq!(
            compiled.column_type(value),
            Some(FieldType::Float),
            "{read}"
        );
    }
    assert!(
        !board.sql.contains("/ 100) AS `spend_per_run`"),
        "a ratio reads `spend` already in whole units: {}",
        board.sql
    );
    let currencies: BTreeMap<&str, String> = board
        .currencies()
        .iter()
        .map(|(name, currency)| (name.as_str(), String::from(currency.clone())))
        .collect();
    assert_eq!(
        currencies,
        BTreeMap::from([
            ("average", "EUR".to_owned()),
            ("spend", "USD".to_owned()),
            ("spend_per_run", "USD".to_owned())
        ])
    );
}

fn priced_divide(divide: &serde_json::Value) -> MetricQuery {
    query(json!({
        "table": "silver.runs",
        "fields": [
            { "column": "cost_cents", "type": "int", "agg": "sum", "as_name": "spend",
              "money": { "currency": "USD", "cents": true } },
            { "column": "fee_cents", "type": "int", "agg": "sum", "as_name": "fee_cents" },
            { "agg": "count", "type": "int", "as_name": "runs" },
            divide
        ]
    }))
}

#[test]
fn a_divide_over_money_names_only_its_currency_and_no_cents() {
    let other_currency: fn(&MoneyConflict) -> bool = |conflict| {
        matches!(conflict, MoneyConflict::OtherCurrency { named, read }
            if named.as_str() == "EUR" && read.as_str() == "USD")
    };
    let cents: fn(&MoneyConflict) -> bool = |conflict| matches!(conflict, MoneyConflict::Cents);
    let refused = [
        (
            json!({ "divide": ["spend", "runs"], "type": "float", "as_name": "per_run",
                    "money": { "currency": "EUR" } }),
            other_currency,
        ),
        (
            json!({ "divide": ["runs", "spend"], "type": "float", "as_name": "per_run",
                    "money": { "currency": "EUR" } }),
            other_currency,
        ),
        (
            json!({ "divide": ["spend", "runs"], "type": "float", "as_name": "per_run",
                    "money": { "currency": "USD", "cents": true } }),
            cents,
        ),
    ];

    for (divide, expected) in refused {
        let answer = priced_divide(&divide).compile(&people());

        assert!(
            matches!(
                &answer,
                Err(MetricQueryError::MoneyConflict { as_name, conflict })
                    if as_name == "per_run" && expected(conflict)
            ),
            "should refuse: {divide}: {answer:?}"
        );
    }
}

#[test]
fn a_divide_restates_the_currency_it_reads_or_turns_raw_cents_into_whole_units() {
    let restated = json!({ "divide": ["spend", "runs"], "type": "float", "as_name": "per_run",
                           "money": { "currency": "USD" } });
    let from_cents = json!({ "divide": ["fee_cents", "runs"], "type": "float", "as_name": "per_run",
                             "money": { "currency": "USD", "cents": true } });

    for (divide, divided) in [(restated, false), (from_cents, true)] {
        let compiled = priced_divide(&divide)
            .compile(&people())
            .unwrap_or_else(|error| panic!("{divide} compiles: {error}"));

        assert_eq!(
            compiled.currencies().get("per_run").map(Currency::as_str),
            Some("USD"),
            "{divide}"
        );
        let sql = &compiled.sql;
        assert_eq!(
            sql.contains("/ nullIf(`runs`, 0)) / 100) AS `per_run`"),
            divided,
            "{divide}: {sql}"
        );
    }
}

#[test]
fn a_divide_of_money_by_a_value_that_is_not_money_keeps_the_currency() {
    let cases = [
        (
            json!({ "divide": ["spend", "runs"], "type": "float", "as_name": "per_run" }),
            Some("USD"),
        ),
        (
            json!({ "divide": ["fee_cents", "runs"], "type": "float", "as_name": "per_run" }),
            None,
        ),
        (
            json!({ "divide": ["runs", "spend"], "type": "float", "as_name": "per_run" }),
            None,
        ),
        (
            json!({ "divide": ["spend", "spend"], "type": "float", "as_name": "per_run" }),
            None,
        ),
        (
            json!({ "divide": ["spend", "runs"], "type": "float", "as_name": "per_run", "percent": true }),
            None,
        ),
    ];

    for (divide, expected) in cases {
        let compiled = priced_divide(&divide)
            .compile(&people())
            .unwrap_or_else(|error| panic!("{divide} compiles: {error}"));

        assert_eq!(
            compiled.currencies().get("per_run").map(Currency::as_str),
            expected,
            "{divide}"
        );
    }
}

#[test]
fn a_divide_of_a_divide_over_money_keeps_the_currency() {
    let metric = query(json!({
        "table": "silver.runs",
        "fields": [
            { "column": "cost", "type": "float", "agg": "sum", "as_name": "spend",
              "money": { "currency": "EUR" } },
            { "agg": "count", "type": "int", "as_name": "runs" },
            { "column": "day", "type": "string", "agg": "count_distinct", "as_name": "days" },
            { "divide": ["spend", "runs"], "type": "float", "as_name": "per_run" },
            { "divide": ["per_run", "days"], "type": "float", "as_name": "per_run_per_day" }
        ]
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("the metric compiles: {error}"));

    assert_eq!(
        compiled
            .currencies()
            .get("per_run_per_day")
            .map(Currency::as_str),
        Some("EUR")
    );
}

#[test]
fn a_cents_field_divides_once_in_a_filled_run() {
    let metric = query(json!({
        "table": "silver.runs",
        "time": { "column": "finished_at", "type": "datetime" },
        "fields": [
            { "column": "cost_cents", "type": "int", "agg": "sum", "as_name": "spend",
              "money": { "currency": "USD", "cents": true } }
        ]
    }));

    let compiled = compiled(
        &metric,
        "2026-09-01/2026-09-08",
        true,
        TableEngine::MergeTree,
    );

    let sql = &compiled.sql;
    assert!(sql.contains(" WITH FILL "), "{sql}");
    assert!(
        sql.contains("(sum(`cost_cents`) / 100) AS `spend`"),
        "{sql}"
    );
    assert_eq!(sql.matches("/ 100)").count(), 1, "{sql}");
    assert_eq!(compiled.column_type("spend"), Some(FieldType::Float));
}

#[test]
fn money_on_text_a_duration_or_a_percent_is_refused() {
    let usd = json!({ "currency": "USD" });
    let refused = [
        json!({ "column": "tool", "type": "string", "as_name": "spend", "money": usd }),
        json!({ "column": "cost", "type": "int", "agg": "sum", "as_name": "spend", "unit": "h", "money": usd }),
        json!({ "divide": ["cost", "runs"], "type": "float", "as_name": "spend", "percent": true, "money": usd }),
    ];

    for field in refused {
        let metric = query(json!({
            "table": "silver.runs",
            "fields": [
                { "column": "cost", "type": "int", "agg": "sum", "as_name": "cost" },
                { "agg": "count", "type": "int", "as_name": "runs" },
                field.clone()
            ]
        }));

        assert!(
            matches!(
                metric.compile(&people()),
                Err(MetricQueryError::Money(ref name)) if name == "spend"
            ),
            "should refuse: {field}"
        );
    }
}

fn seats_snapshot(fields: &serde_json::Value) -> MetricQuery {
    query(json!({
        "table": "silver.seat_snapshots",
        "time": { "column": "snapshot_date" },
        "fields": fields
    }))
}

#[test]
fn a_last_value_reads_the_latest_row_of_each_bucket_by_the_metric_time() {
    let metric = seats_snapshot(&json!([
        { "column": "used_to_date", "type": "int", "agg": "last", "as_name": "used" },
        { "column": "used_to_date", "type": "int", "agg": "last", "as_name": "used_by_a",
          "when": [{ "column": "org", "type": "string", "op": "eq", "value": "a" }] }
    ]));

    let compiled = compiled(
        &metric,
        "2026-09-01/2026-09-08",
        true,
        TableEngine::MergeTree,
    );

    let sql = &compiled.sql;
    assert!(
        sql.contains(
            "tupleElement(argMax(tuple(toNullable(`used_to_date`)), `snapshot_date`), 1) AS `used`"
        ),
        "the latest row keeps its null, and no row reads null: {sql}"
    );
    assert!(
        sql.contains(
            "tupleElement(argMaxIf(tuple(toNullable(`used_to_date`)), `snapshot_date`, `org` = ?), 1) AS `used_by_a`"
        ),
        "{sql}"
    );
    assert!(
        sql.contains("if(`__rows` = 0, NULL, `used`) AS `used`"),
        "a bucket with no snapshot has no last value: {sql}"
    );
    assert_eq!(compiled.column_type("used"), Some(FieldType::Int));
}

#[test]
fn a_last_value_needs_a_time_source() {
    let metric = query(json!({
        "table": "silver.seat_snapshots",
        "fields": [{ "column": "used_to_date", "type": "int", "agg": "last", "as_name": "used" }]
    }));

    assert!(
        matches!(
            metric.compile(&people()),
            Err(MetricQueryError::LastWithoutClock(ref name)) if name == "used"
        ),
        "{:?}",
        metric.compile(&people())
    );
}

#[test]
fn a_count_or_a_sum_without_zero_fill_leaves_a_bucket_with_no_row_empty() {
    let metric = seats_snapshot(&json!([
        { "column": "used_to_date", "type": "int", "agg": "sum", "as_name": "used", "zero_fill": false },
        { "agg": "count", "type": "int", "as_name": "members", "zero_fill": false },
        { "agg": "count", "type": "int", "as_name": "rows" }
    ]));

    let compiled = compiled(
        &metric,
        "2026-09-01/2026-09-08",
        true,
        TableEngine::MergeTree,
    );

    let sql = &compiled.sql;
    for (column, empty) in [("used", "NULL"), ("members", "NULL"), ("rows", "0")] {
        assert!(
            sql.contains(&format!(
                "if(`__rows` = 0, {empty}, `{column}`) AS `{column}`"
            )),
            "`{column}` reads {empty} in a bucket with no row: {sql}"
        );
    }
    assert!(!metric.adds_up("used") && !metric.adds_up("members") && metric.adds_up("rows"));
}

#[test]
fn a_metric_that_pins_its_grain_buckets_by_it_whatever_the_range() {
    let mut body = runs_per_repo_body();
    body["grain"] = json!("month");
    let pinned = query(body);

    for (token, rows) in [("PQC", 3), ("P1Y", 13), ("PMC", 1)] {
        let compiled = compiled(&pinned, token, true, TableEngine::MergeTree);

        let sql = &compiled.sql;
        assert!(
            sql.contains("toStartOfMonth(toDateTime(`started_at`, 'UTC'), 'UTC') AS `bucket`")
                && sql.contains("STEP INTERVAL 1 MONTH"),
            "{token}: {sql}"
        );
        assert_eq!(
            compiled.grain(),
            Some(crate::v3::domain::query::time_window::Grain::Month)
        );
        assert!(
            sql.contains(&format!(
                "max(`__series`) OVER () > {} AS `__cut`",
                1000 / rows
            )),
            "{token} makes {rows} rows a series, a part month included: {sql}"
        );
    }
    let total = compiled(&pinned, "PQC", false, TableEngine::MergeTree);
    assert!(!total.sql.contains("`bucket`"), "{}", total.sql);
}

#[test]
fn a_pinned_coarse_grain_on_a_rolling_range_reads_the_range_and_fills_from_its_first_whole_bucket()
{
    let cases = [
        ("week", "P7D", "1788447600000", "1788739200000", "WEEK"),
        ("month", "P30D", "1786460400000", "1788220800000", "MONTH"),
    ];

    for (grain, token, from, first_whole, unit) in cases {
        let mut body = runs_per_repo_body();
        body["grain"] = json!(grain);
        let compiled = compiled(&query(body), token, true, TableEngine::MergeTree);

        assert_eq!(
            compiled.binds[..3],
            [from, "1789052400000", first_whole].map(str::to_owned),
            "{token} by {grain} reads the whole range at 2026-09-10T15:00Z and fills from the \
             first {grain} it holds whole: {:?}",
            compiled.binds
        );
        assert!(
            compiled.sql.contains(&format!("STEP INTERVAL 1 {unit}"))
                && compiled
                    .sql
                    .contains("max(`__series`) OVER () > 500 AS `__cut`"),
            "{token} by {grain} answers the part {grain} at the start and the {grain} of now: {}",
            compiled.sql
        );
    }
}

#[test]
fn a_metric_fills_to_the_end_of_its_range_unless_it_fills_to_its_data() {
    let range = "2026-09-01/2026-09-08";
    let mut body = runs_per_repo_body();
    let to_window = compiled(&query(body.clone()), range, true, TableEngine::MergeTree).sql;
    body["fill_to"] = json!("data");
    let to_data = compiled(&query(body.clone()), range, true, TableEngine::MergeTree).sql;

    assert!(
        to_window.contains(" WITH FILL ") && !to_window.contains("__latest"),
        "{to_window}"
    );
    assert!(
        to_data.contains("maxIf(`bucket`, `__rows` > 0) OVER () AS `__latest`")
            && to_data.contains("WHERE `__seen` > 0 AND `bucket` <= `__latest`"),
        "{to_data}"
    );
    body["fill_to"] = json!("never");
    assert!(
        serde_json::from_value::<MetricQuery>(body).is_err(),
        "should refuse: fill_to never"
    );
}

#[test]
fn a_grain_is_hour_day_week_or_month() {
    let mut body = runs_per_repo_body();
    body["grain"] = json!("year");

    assert!(serde_json::from_value::<MetricQuery>(body).is_err());
}

fn runs_per_repo() -> MetricQuery {
    query(runs_per_repo_body())
}

fn runs_per_repo_body() -> serde_json::Value {
    json!({
        "table": "silver.ci_runs",
        "time": { "column": "started_at" },
        "fields": [
            { "column": "repo", "type": "string", "as_name": "repo" },
            { "agg": "count", "type": "int", "as_name": "runs" },
            { "column": "minutes", "type": "int", "agg": "sum", "as_name": "total_minutes" },
            { "column": "minutes", "type": "int", "agg": "avg", "as_name": "mean" },
            { "column": "minutes", "type": "int", "agg": "max", "as_name": "longest" },
            { "divide": ["total_minutes", "runs"], "type": "float", "as_name": "per_run" }
        ],
        "group_by": ["repo"]
    })
}

#[test]
fn a_bucketed_run_of_one_series_asks_for_no_cut() {
    let mut body = runs_per_repo_body();
    body["fields"] = json!([{ "agg": "count", "type": "int", "as_name": "runs" }]);
    body.as_object_mut().map(|object| object.remove("group_by"));

    let compiled = compiled(
        &query(body),
        "2026-09-01/2026-09-08",
        true,
        TableEngine::MergeTree,
    );

    assert!(
        !compiled.sql.contains("__cut"),
        "a run with no series has no cut column to read: {}",
        compiled.sql
    );
}

#[test]
fn a_bucketed_run_answers_every_bucket_of_its_window_for_each_series() {
    let compiled = compiled(
        &runs_per_repo(),
        "2026-09-01/2026-09-08",
        true,
        TableEngine::MergeTree,
    );
    let day = "toStartOfDay(toDateTime(fromUnixTimestamp64Milli(?, 'UTC'), 'UTC'), 'UTC')";

    assert!(
        compiled.sql.starts_with(
            "SELECT `bucket`, `repo`, if(`__rows` = 0, 0, `runs`) AS `runs`, \
             if(`__rows` = 0, 0, `total_minutes`) AS `total_minutes`, \
             if(`__rows` = 0, NULL, `mean`) AS `mean`, \
             if(`__rows` = 0, NULL, `longest`) AS `longest`, \
             if(`__rows` = 0, NULL, `per_run`) AS `per_run`, `__cut` \
             FROM (SELECT *, max(`__rows`) OVER () AS `__seen` FROM (SELECT "
        ),
        "{}",
        compiled.sql
    );
    assert!(
        compiled
            .sql
            .contains(", count() AS `__rows` FROM (SELECT * FROM `silver`.`ci_runs` WHERE `insight_tenant_id` = '7e570000-0000-4000-8000-000000000001' SETTINGS asterisk_include_materialized_columns = 1, asterisk_include_alias_columns = 1) WHERE "),
        "{}",
        compiled.sql
    );
    assert!(
        compiled.sql.contains(
            "FROM (SELECT *, max(`__rows`) OVER () AS `__seen` FROM (SELECT * EXCEPT (`__series`) \
             FROM (SELECT *, max(`__series`) OVER () > 142 AS `__cut` \
             FROM (SELECT *, dense_rank() OVER (ORDER BY `repo`) AS `__series` FROM (SELECT "
        ),
        "{}",
        compiled.sql
    );
    assert!(
        compiled.sql.ends_with(&format!(
            "GROUP BY `bucket`, `repo`))) WHERE `__series` <= 142 ORDER BY `repo`, `bucket` \
             WITH FILL FROM {day} TO {day} + INTERVAL 1 DAY STEP INTERVAL 1 DAY)) \
             WHERE `__seen` > 0 ORDER BY `bucket`, `repo` LIMIT 1000"
        )),
        "7 buckets in the default limit of 1000 rows keep 142 whole series: {}",
        compiled.sql
    );
    assert_eq!(
        compiled.binds,
        vec![
            "1788220800000".to_owned(),
            "1788825600000".to_owned(),
            "1788220800000".to_owned(),
            "1788825599999".to_owned()
        ],
        "the fill starts at the bucket of the first millisecond and ends past the bucket of the last"
    );
}

#[test]
fn every_grain_fills_by_its_own_step_from_the_bucket_of_the_window_start() {
    for (token, bound, unit) in [
        (
            "PDC",
            "toStartOfHour(toDateTime(fromUnixTimestamp64Milli(?, 'UTC'), 'UTC'), 'UTC')",
            "HOUR",
        ),
        (
            "P30D",
            "toStartOfDay(toDateTime(fromUnixTimestamp64Milli(?, 'UTC'), 'UTC'), 'UTC')",
            "DAY",
        ),
        (
            "PQC",
            "toStartOfWeek(toDateTime(fromUnixTimestamp64Milli(?, 'UTC'), 'UTC'), 1, 'UTC')",
            "WEEK",
        ),
        (
            "P1Y",
            "toStartOfMonth(toDateTime(fromUnixTimestamp64Milli(?, 'UTC'), 'UTC'), 'UTC')",
            "MONTH",
        ),
    ] {
        let sql = compiled(&runs_per_repo(), token, true, TableEngine::MergeTree).sql;

        assert!(
            sql.contains(&format!(
                "WITH FILL FROM {bound} TO {bound} + INTERVAL 1 {unit} STEP INTERVAL 1 {unit})"
            )),
            "{token}: {sql}"
        );
    }
}

#[test]
fn an_unbounded_window_answers_only_the_buckets_that_hold_a_row() {
    let compiled = compiled(&runs_per_repo(), "inf", true, TableEngine::MergeTree);

    assert!(
        !compiled.sql.contains("WITH FILL") && !compiled.sql.contains("__rows"),
        "{}",
        compiled.sql
    );
    assert!(
        compiled.sql.ends_with(
            "GROUP BY `bucket`, `repo` ORDER BY `bucket` DESC, `repo` LIMIT 1000) \
             ORDER BY `bucket`, `repo`"
        ),
        "the limit keeps the newest buckets: {}",
        compiled.sql
    );
}

#[test]
fn a_run_with_no_bucket_or_no_aggregate_fills_nothing() {
    let listed = query(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "fields": [{ "column": "actor", "type": "string", "as_name": "actor" }]
    }));
    let distinct = query(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "fields": [{ "column": "actor", "type": "string", "as_name": "actor" }],
        "group_by": ["actor"]
    }));
    let unbucketed = compiled(&runs_per_repo(), "P30D", false, TableEngine::MergeTree).sql;
    let unwindowed = runs_per_repo()
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"))
        .sql;

    for sql in [
        unbucketed,
        unwindowed,
        compiled(&listed, "P30D", true, TableEngine::MergeTree).sql,
        compiled(&distinct, "P30D", true, TableEngine::MergeTree).sql,
    ] {
        assert!(
            !sql.contains("WITH FILL") && !sql.contains("__rows"),
            "{sql}"
        );
    }
}

#[test]
fn a_distinct_count_counts_each_value_of_its_field_once() {
    let metric = query(json!({
        "table": "silver.activity_days",
        "fields": [
            { "column": "person_id", "type": "string", "agg": "count_distinct", "as_name": "active" },
            { "column": "person_id", "type": "string", "agg": "count_distinct", "as_name": "authors",
              "when": [{ "column": "kind", "type": "string", "op": "eq", "value": "commit" }] }
        ]
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    for expected in [
        "uniqExact(`person_id`) AS `active`",
        "uniqExactIf(`person_id`, `kind` = ?) AS `authors`",
    ] {
        assert!(
            compiled.sql.contains(expected),
            "should select {expected}: {}",
            compiled.sql
        );
    }
    for column in ["active", "authors"] {
        assert_eq!(compiled.column_types[column], FieldType::Int, "{column}");
    }
    assert_eq!(
        metric.column_kinds(None, false),
        vec![
            ("active".to_owned(), ColumnKind::Number),
            ("authors".to_owned(), ColumnKind::Number)
        ]
    );
}

#[test]
fn a_distinct_count_needs_a_field_to_count_and_its_exact_name() {
    let counted_nothing = query(json!({
        "table": "events",
        "fields": [{ "agg": "count_distinct", "type": "int", "as_name": "active" }]
    }));
    assert!(matches!(
        counted_nothing.compile(&people()),
        Err(MetricQueryError::FieldSource(_))
    ));

    for misspelt in ["distinct", "countdistinct", "count-distinct", "uniq"] {
        let parsed: Result<MetricQuery, _> = serde_json::from_value(json!({
            "table": "events",
            "fields": [{ "column": "actor", "type": "string", "agg": misspelt, "as_name": "n" }]
        }));
        assert!(parsed.is_err(), "should refuse: {misspelt}");
    }
}

#[test]
fn over_a_dataset_a_distinct_count_reads_a_field_of_any_type() {
    let declaration = reviews_declaration();
    let over = over::Over {
        declaration: &declaration,
        database: "insight_datasets",
        table: "ds_reviews_1",
    };
    let metric = query(json!({
        "dataset": "reviews",
        "fields": [
            { "field": "reviewer", "type": "string", "agg": "count_distinct", "as_name": "reviewers" }
        ]
    }));

    let compiled = metric
        .compile_over(&people(), &Window::legacy(), over)
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled.sql.contains(
            "uniqExact(coalesce(nullIf(`__p0`.`person_id`, ''), \
             JSONExtract(`__f`.raw_data, 'reviewer', 'Nullable(String)'))) AS `reviewers`"
        ),
        "a person field counts each resolved person once, and a handle no person holds as \
         itself: {}",
        compiled.sql
    );
    assert_eq!(compiled.column_types["reviewers"], FieldType::Int);
}

#[test]
fn a_percentile_takes_the_value_at_its_level_and_keeps_the_unit() {
    let metric = query(json!({
        "table": "silver.pull_requests",
        "fields": [
            { "column": "cycle_hours", "type": "float", "agg": "percentile", "p": 0.5,
              "as_name": "median_cycle", "unit": "h" },
            { "column": "cycle_hours", "type": "float", "agg": "percentile", "p": 0.85,
              "as_name": "merged_p85", "unit": "h",
              "when": [{ "column": "state", "type": "string", "op": "eq", "value": "merged" }] },
            { "column": "comments", "type": "int", "agg": "percentile", "p": 0.95,
              "as_name": "comments_p95" }
        ]
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    for expected in [
        "quantileExactInclusiveOrNull(0.5)(`cycle_hours`) AS `median_cycle`",
        "quantileExactInclusiveIfOrNull(0.85)(`cycle_hours`, `state` = ?) AS `merged_p85`",
        "quantileExactInclusiveOrNull(0.95)(`comments`) AS `comments_p95`",
    ] {
        assert!(
            compiled.sql.contains(expected),
            "should select {expected}: {}",
            compiled.sql
        );
    }
    assert_eq!(compiled.unit_of("median_cycle"), Some(Unit::Hours));
    assert_eq!(compiled.unit_of("merged_p85"), Some(Unit::Hours));
    assert_eq!(compiled.column_types["median_cycle"], FieldType::Float);
    assert_eq!(
        compiled.column_types["comments_p95"],
        FieldType::Float,
        "a percentile of whole numbers can fall between two of them"
    );
    assert!(
        metric
            .column_kinds(None, false)
            .iter()
            .all(|(_, kind)| *kind == ColumnKind::Number)
    );
}

#[test]
fn a_percentile_level_lies_strictly_between_zero_and_one() {
    let percentile = |extra: serde_json::Value| {
        let mut field = json!({ "column": "cycle_hours", "type": "float", "as_name": "p" });
        for (key, value) in extra.as_object().into_iter().flatten() {
            field[key] = value.clone();
        }
        serde_json::from_value::<MetricQuery>(json!({ "table": "prs", "fields": [field] }))
    };

    for admitted in [0.01, 0.5, 0.85, 0.999] {
        assert!(
            percentile(json!({ "agg": "percentile", "p": admitted })).is_ok(),
            "should admit: {admitted}"
        );
    }
    for refused in [
        json!({ "agg": "percentile", "p": 0 }),
        json!({ "agg": "percentile", "p": 1 }),
        json!({ "agg": "percentile", "p": 85 }),
        json!({ "agg": "percentile", "p": -0.5 }),
        json!({ "agg": "percentile", "p": "0.5" }),
        json!({ "agg": "percentile" }),
        json!({ "agg": "avg", "p": 0.5 }),
        json!({ "p": 0.5 }),
    ] {
        assert!(
            percentile(refused.clone()).is_err(),
            "should refuse: {refused}"
        );
    }
}

#[test]
fn a_percentile_of_text_is_refused() {
    let metric = query(json!({
        "table": "prs",
        "fields": [
            { "column": "state", "type": "string", "agg": "percentile", "p": 0.5, "as_name": "p" }
        ]
    }));

    assert!(matches!(
        metric.compile(&people()),
        Err(MetricQueryError::PercentileOfText(ref name)) if name == "p"
    ));

    let declaration = reviews_declaration();
    let over = over::Over {
        declaration: &declaration,
        database: "insight_datasets",
        table: "ds_reviews_1",
    };
    let over_text = query(json!({
        "dataset": "reviews",
        "fields": [
            { "field": "reviewer", "type": "float", "agg": "percentile", "p": 0.5, "as_name": "p" }
        ]
    }));
    assert!(matches!(
        over_text.compile_over(&people(), &Window::legacy(), over),
        Err(MetricQueryError::PercentileOfText(ref name)) if name == "p"
    ));
}

fn reviews_with_unassigned_reviewers() -> crate::v3::domain::kinds::dataset::declaration::Declaration
{
    serde_json::from_value(json!({
        "title": "Reviews",
        "fields": [
            { "name": "reviewer", "path": "reviewer", "type": "string", "person": "email",
              "absent_value": "Unassigned" },
            { "name": "comments", "path": "comments", "type": "int" },
            { "name": "reviewed_at", "path": "reviewed_at", "type": "datetime",
              "default_clock": true }
        ]
    }))
    .unwrap_or_else(|error| panic!("the declaration parses: {error}"))
}

#[test]
fn a_distinct_count_of_a_person_counts_people_and_never_the_absent_substitute() {
    let declaration = reviews_with_unassigned_reviewers();
    let over = over::Over {
        declaration: &declaration,
        database: "insight_datasets",
        table: "ds_reviews_1",
    };
    let metric = query(json!({
        "dataset": "reviews",
        "fields": [
            { "field": "reviewer", "type": "string", "as_name": "reviewer" },
            { "field": "reviewer", "type": "string", "agg": "count_distinct", "as_name": "people" },
            { "agg": "count", "type": "int", "as_name": "reviews" }
        ],
        "group_by": ["reviewer"]
    }));

    let sql = metric
        .compile_over(&people(), &Window::legacy(), over)
        .unwrap_or_else(|error| panic!("compiles: {error}"))
        .sql;

    assert!(
        sql.contains(
            "uniqExact(coalesce(nullIf(`__p1`.`person_id`, ''), \
             JSONExtract(`__f`.raw_data, 'reviewer', 'Nullable(String)'))) AS `people`"
        ),
        "should count the resolved person, else the raw handle: {sql}"
    );
    assert!(
        sql.contains(
            "coalesce(nullIf(`__p0`.`display_name`, ''), \
             ifNull(JSONExtract(`__f`.raw_data, 'reviewer', 'Nullable(String)'), 'Unassigned')) \
             AS `reviewer`"
        ),
        "the shown group still reads the name and the substitute: {sql}"
    );
}

fn reviewers_per_author() -> MetricQuery {
    query(json!({
        "table": "silver.class_reviews",
        "time": { "column": "reviewed_at", "type": "datetime" },
        "fields": [
            { "column": "author_email", "type": "string", "as_name": "author", "person": "email" },
            { "column": "reviewer_email", "type": "string", "as_name": "reviewers",
              "person": "email", "agg": "count_distinct" }
        ],
        "group_by": ["author"]
    }))
}

#[test]
fn a_personal_value_and_a_board_count_the_same_distinct_people() {
    let counted = "uniqExact(coalesce(nullIf(`__p1`.`person_id`, ''), `__f`.`reviewer_email`)) \
                   AS `reviewers`";
    let joined =
        " LEFT JOIN __people_by_email AS `__p1` ON `__p1`.`handle` = `__f`.`reviewer_email`";
    let settings = personal_metric("author", "reviewers");

    let board = reviewers_per_author()
        .compile_window(&people(), &september_week(), TableEngine::Other, None)
        .unwrap_or_else(|error| panic!("compiles: {error}"))
        .sql;
    let personal = reviewers_per_author()
        .personal_values(
            &settings,
            &[person(1)],
            &september_week(),
            &people(),
            TableEngine::Other,
            None,
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"))
        .sql;
    let team = reviewers_per_author()
        .team_value(
            &settings,
            &[person(1)],
            &september_week(),
            &people(),
            TableEngine::Other,
            None,
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"))
        .sql;

    for (read, sql) in [("board", &board), ("personal", &personal), ("team", &team)] {
        assert!(sql.contains(counted), "{read} should count people: {sql}");
        assert!(
            sql.contains(joined),
            "{read} should resolve the reviewer: {sql}"
        );
        assert_eq!(
            sql.matches("__people_by_email AS (").count(),
            1,
            "{read} should declare the email people once: {sql}"
        );
    }
}

#[test]
fn a_plain_metric_refuses_an_as_name_the_service_writes_itself() {
    let named = |as_name: &str| {
        query(json!({
            "table": "events",
            "time": { "column": "occurred_at" },
            "fields": [{ "agg": "count", "type": "int", "as_name": as_name }]
        }))
        .compile_window(
            &people(),
            &window("P7D", true),
            TableEngine::MergeTree,
            None,
        )
    };

    for reserved in [
        "__rows", "__seen", "__series", "__rank", "__total", "__mine",
    ] {
        assert!(
            matches!(
                named(reserved),
                Err(MetricQueryError::ReservedName(ref refused)) if refused == reserved
            ),
            "should refuse: {reserved}"
        );
    }
    for admitted in ["rows", "_rows", "rows__"] {
        assert!(named(admitted).is_ok(), "should admit: {admitted}");
    }
}

#[test]
fn a_rolling_range_reads_every_row_of_its_range_and_fills_from_the_first_day_it_holds_whole() {
    let bucketed = compiled(&runs_per_repo(), "P7D", true, TableEngine::MergeTree);
    let total = compiled(&runs_per_repo(), "P7D", false, TableEngine::MergeTree);
    let range = ["1788447600000".to_owned(), "1789052400000".to_owned()];
    let first_whole_day = "1788480000000".to_owned();

    for (run, binds) in [("bucketed", &bucketed.binds), ("total", &total.binds)] {
        assert_eq!(
            binds[..2],
            range,
            "the {run} run reads P7D at 2026-09-10T15:00Z from 2026-09-03T15:00Z: {binds:?}"
        );
    }
    assert_eq!(
        bucketed.binds[2], first_whole_day,
        "the fill starts at 2026-09-04T00:00Z, the first day the range holds whole: {:?}",
        bucketed.binds
    );
    assert!(
        bucketed
            .sql
            .contains("WHERE `__series` <= 125 ORDER BY `repo`, `bucket` WITH FILL"),
        "7 whole days and the part of 2026-09-03 make 8 rows a series in a limit of 1000: {}",
        bucketed.sql
    );
}

#[test]
fn a_window_with_more_buckets_than_the_limit_answers_only_the_buckets_that_hold_rows() {
    let metric = query(json!({
        "table": "silver.ci_runs",
        "time": { "column": "started_at" },
        "fields": [{ "agg": "count", "type": "int", "as_name": "runs" }],
        "limit": 5
    }));

    let sql = compiled(&metric, "P30D", true, TableEngine::MergeTree).sql;

    assert!(
        !sql.contains("WITH FILL") && !sql.contains("__rows"),
        "30 day buckets do not fit a limit of 5 rows: {sql}"
    );
    assert!(
        sql.ends_with("GROUP BY `bucket` ORDER BY `bucket` DESC LIMIT 5) ORDER BY `bucket`"),
        "the limit keeps the newest buckets: {sql}"
    );
}

#[test]
fn an_hourly_metric_over_a_year_keeps_its_newest_hours_under_the_default_limit() {
    let metric = query(json!({
        "table": "silver.ci_runs",
        "time": { "column": "started_at" },
        "grain": "hour",
        "fields": [{ "agg": "count", "type": "int", "as_name": "runs" }]
    }));

    let compiled = compiled(&metric, "P1Y", true, TableEngine::MergeTree);

    assert!(
        compiled
            .sql
            .ends_with("GROUP BY `bucket` ORDER BY `bucket` DESC LIMIT 1000) ORDER BY `bucket`"),
        "8760 hours do not fit 1000 rows, and the last complete hour must stay: {}",
        compiled.sql
    );
    assert!(compiled.unfilled, "{}", compiled.sql);
}

#[test]
fn an_ordered_and_limited_run_keeps_the_whole_series_that_rank_first_by_its_order() {
    let cases = [
        (
            json!({ "field": "runs", "direction": "desc" }),
            Some("sum(`runs`) OVER (PARTITION BY `repo`) AS `__score`"),
            "ORDER BY `__score` DESC, `repo`",
            "a count ranks by its total, most first",
        ),
        (
            json!({ "field": "total_minutes" }),
            Some("sum(`total_minutes`) OVER (PARTITION BY `repo`) AS `__score`"),
            "ORDER BY `__score` ASC, `repo`",
            "a sum ranks by its total, least first",
        ),
        (
            json!({ "field": "mean", "direction": "desc" }),
            Some("max(`mean`) OVER (PARTITION BY `repo`) AS `__score`"),
            "ORDER BY `__score` DESC, `repo`",
            "an average ranks by its highest bucket",
        ),
        (
            json!({ "field": "per_run" }),
            Some("min(`per_run`) OVER (PARTITION BY `repo`) AS `__score`"),
            "ORDER BY `__score` ASC, `repo`",
            "a divide ranks by its lowest bucket when ascending",
        ),
        (
            json!({ "field": "repo", "direction": "desc" }),
            None,
            "ORDER BY `repo`) AS `__series`",
            "an order by a key ranks by the keys",
        ),
        (
            json!(null),
            None,
            "ORDER BY `repo`) AS `__series`",
            "no order ranks by the keys",
        ),
    ];

    for (order, score, ranking, case) in cases {
        let mut body = runs_per_repo_body();
        body["order_by"] = order;
        body["limit"] = json!(100);

        let sql = compiled(
            &query(body),
            "2026-09-01/2026-09-08",
            true,
            TableEngine::MergeTree,
        )
        .sql;

        match score {
            Some(score) => assert!(sql.contains(score), "{case}: {sql}"),
            None => assert!(!sql.contains("__score"), "{case}: {sql}"),
        }
        assert!(
            sql.contains(&format!("dense_rank() OVER ({ranking}")),
            "{case}: {sql}"
        );
        assert!(
            sql.contains(
                "max(`__series`) OVER () > 14 AS `__cut` FROM (SELECT *, dense_rank() OVER ("
            ) && sql.contains("WHERE `__series` <= 14 ORDER BY `repo`, `bucket` WITH FILL FROM "),
            "{case}: 7 buckets in a limit of 100 rows keep 14 whole series and say whether more \
             series ranked: {sql}"
        );
    }
}

#[test]
fn a_fill_over_a_resolved_person_declares_the_people_once_ahead_of_it() {
    let metric = query(json!({
        "table": "silver.class_reviews",
        "time": { "column": "reviewed_at", "type": "datetime" },
        "fields": [
            { "column": "author_email", "type": "string", "as_name": "author", "person": "email" },
            { "agg": "count", "type": "int", "as_name": "reviews" }
        ],
        "group_by": ["author"]
    }));

    let sql = compiled(&metric, "2026-09-01/2026-09-08", true, TableEngine::Other).sql;

    assert!(sql.starts_with("WITH __person_name AS ("), "{sql}");
    assert_eq!(sql.matches("WITH __person_name").count(), 1, "{sql}");
    assert!(
        sql.contains("dense_rank() OVER (ORDER BY `author`) AS `__series`")
            && sql.contains("ORDER BY `author`, `bucket` WITH FILL FROM "),
        "{sql}"
    );
}

#[test]
fn over_a_dataset_a_bucketed_run_fills_whole_series() {
    let declaration = reviews_declaration();
    let over = over::Over {
        declaration: &declaration,
        database: "insight_datasets",
        table: "ds_reviews_1",
    };

    let compiled = comments_by_reviewer()
        .compile_over(&people(), &window("2026-09-01/2026-09-08", true), over)
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(
        compiled
            .sql
            .contains("WHERE `__series` <= 142 ORDER BY `reviewer`, `bucket` WITH FILL FROM "),
        "{}",
        compiled.sql
    );
    assert!(
        compiled.sql.starts_with("WITH ") && compiled.sql.ends_with("LIMIT 1000"),
        "{}",
        compiled.sql
    );
    assert_eq!(
        compiled.binds[compiled.binds.len() - 2..],
        ["1788220800000".to_owned(), "1788825599999".to_owned()],
        "the fill binds come last, after the window and any filter"
    );
}

#[test]
fn a_chain_of_divides_that_each_reuse_one_result_compiles_in_one_pass() {
    let mut fields = vec![json!({ "agg": "count", "type": "int", "as_name": "f0" })];
    for step in 1..=40 {
        let previous = format!("f{}", step - 1);
        fields.push(json!({
            "as_name": format!("f{step}"), "type": "float", "divide": [previous, previous]
        }));
    }
    let metric = query(json!({ "table": "events", "fields": fields }));
    let (sent, received) = std::sync::mpsc::channel();

    std::thread::spawn(move || {
        let compiled = metric.compile(&people());
        let _ = sent.send(compiled.map(|_| ()).map_err(|error| error.to_string()));
    });

    let compiled = received
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap_or_else(|error| {
            panic!("a lookup that visits each earlier field again per divide never ends: {error}")
        });
    assert!(compiled.is_ok(), "{compiled:?}");
}
