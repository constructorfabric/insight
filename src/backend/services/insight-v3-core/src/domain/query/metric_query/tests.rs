use serde_json::json;

use super::field::{MAX_IDENTIFIER_CHARS, coerce_value};
use super::*;
use crate::domain::query::metric_query::TableEngine;
use crate::domain::query::time_window::{RequestedRange, Window, WindowRequest};

fn query(value: serde_json::Value) -> MetricQuery {
    serde_json::from_value(value).unwrap_or_else(|error| panic!("valid metric: {error}"))
}

fn people() -> People {
    People::new("identity")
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

fn window(token: &str, bucketed: bool) -> crate::domain::query::time_window::Window {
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
        compiled.sql.starts_with(
            "SELECT toStartOfWeek(toDateTime(`occurred_at`, 'UTC'), 1, 'UTC') AS `bucket`, count() AS `total`"
        ),
        "{}",
        compiled.sql
    );
    assert!(
        compiled.sql.contains("GROUP BY `bucket` ORDER BY `bucket`"),
        "{}",
        compiled.sql
    );
    assert_eq!(compiled.binds.len(), 2);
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
fn a_clock_cannot_also_be_a_filter_and_bucket_is_reserved() {
    let filtered = query(json!({
        "table": "events",
        "time": { "json": "occurred_at" },
        "fields": [{ "agg": "count", "type": "int", "as_name": "total" }],
        "filters": [{ "json": "occurred_at", "type": "string", "op": "gte", "value": "synthetic" }]
    }));
    let colliding = query(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "fields": [{ "column": "kind", "type": "string", "as_name": "bucket" }],
        "filters": []
    }));

    assert!(matches!(
        filtered.compile_window(
            &people(),
            &window("P7D", true),
            TableEngine::MergeTree,
            None
        ),
        Err(MetricQueryError::ClockFilter(_))
    ));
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
fn a_clock_cannot_be_reused_by_an_aggregate_condition() {
    let metric = query(json!({
        "table": "events",
        "time": { "column": "occurred_at" },
        "fields": [{
            "agg": "count", "type": "int", "as_name": "total",
            "when": [{ "column": "occurred_at", "type": "string", "op": "gte", "value": "synthetic" }]
        }]
    }));

    assert!(matches!(
        metric.compile_window(
            &people(),
            &window("P7D", true),
            TableEngine::MergeTree,
            None
        ),
        Err(MetricQueryError::ClockFilter(_))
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
            .contains("FROM `events` AS `__f` FINAL LEFT JOIN"),
        "{}",
        compiled.sql
    );
}

#[test]
fn an_undated_query_counts_the_rows_without_a_clock() {
    let metric = timed_metric(&json!({ "column": "occurred_at" }));

    let undated = metric
        .undated_query(TableEngine::MergeTree, None)
        .unwrap_or_else(|error| panic!("the undated count compiles: {error}"))
        .unwrap_or_else(|| panic!("a clocked metric has an undated count"));

    assert_eq!(
        undated.sql,
        "SELECT countIf(isNull(`occurred_at`)) AS undated FROM `events`"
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
        .undated_query(TableEngine::ReplacingMergeTree, None)
        .unwrap_or_else(|error| panic!("the undated count compiles: {error}"))
        .unwrap_or_else(|| panic!("a clocked metric has an undated count"));

    assert!(
        undated.sql.contains("FROM `events` FINAL WHERE `repo` = ?"),
        "{}",
        undated.sql
    );
    assert_eq!(undated.binds.len(), 1);
}

#[test]
fn a_clockless_metric_has_no_undated_count_to_read() {
    let metric = timed_metric(&serde_json::Value::Null);

    let undated = metric
        .undated_query(TableEngine::MergeTree, None)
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
fn a_field_aggregates_only_what_its_own_condition_matches() {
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
            .contains("sumIf(`value`, `measure_key` = ?) AS `passed`"),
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
            .contains("FROM `silver`.`class_git_pull_requests` AS `__f`"),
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
            "WITH __person_name AS (SELECT `person_id`, argMax(`value_effective`, `created_at`) AS `display_name` FROM `identity`.`identity_persons` WHERE `value_type` = 'display_name' GROUP BY `person_id`)"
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
        .compile(&People::new("identity_two"))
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
        merged_by_author("email").compile(&People::new("identity`; DROP TABLE x; --")),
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
         FROM `events` GROUP BY `day` ORDER BY `day` LIMIT 100"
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
        "table": "bronze_github.commits",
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
        "table": "bronze_github.commits",
        "fields": [{ "column": "sha", "type": "string", "as_name": "sha" }],
        "group_by": [],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("the query compiles: {error}"));

    assert!(
        compiled.sql.contains("FROM `bronze_github`.`commits`"),
        "{}",
        compiled.sql
    );
    assert_eq!(metric.database(), Some("bronze_github"));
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
            { "divide": ["summed_int", "counted_int"], "type": "int", "as_name": "rate" }
        ],
        "group_by": [],
        "filters": []
    }));

    let compiled = metric
        .compile(&people())
        .unwrap_or_else(|error| panic!("the query compiles: {error}"));
    let kinds = metric.column_kinds(None, false);

    assert_eq!(kinds.len(), 9);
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
            &crate::domain::query::time_window::Window::legacy(),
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
    let declaration: crate::domain::kinds::dataset::declaration::Declaration =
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
    let declaration: crate::domain::kinds::dataset::declaration::Declaration =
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
    assert_eq!(paged.hidden(), ["__drilldown_record"]);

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
    assert!(paged_grouped.hidden().is_empty());
}

#[test]
fn an_authored_limit_over_a_dataset_cuts_behind_the_records_id() {
    let declaration: crate::domain::kinds::dataset::declaration::Declaration =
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

    assert!(compiled.numbered());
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
    let declaration: crate::domain::kinds::dataset::declaration::Declaration =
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

fn person(seed: u128) -> crate::domain::access::PersonId {
    crate::domain::access::PersonId::new(uuid::Uuid::from_u128(seed))
}

fn personal_metric(
    person_field: &str,
    value_field: &str,
) -> crate::domain::personal::PersonalSettings {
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
            .contains("FROM `silver`.`class_git_pull_requests` AS `__f` FINAL LEFT JOIN"),
        "{}",
        compiled.sql
    );
}

fn reviews_declaration() -> crate::domain::kinds::dataset::declaration::Declaration {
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
            &personal_metric("author", "per_observation"),
            person(1),
            &september_week(),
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
            &personal_metric("author", "lines"),
            person(1),
            &september_week(),
            &people(),
            TableEngine::Other,
            None,
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(over_a_table.numbered());
    assert_eq!(over_a_table.hidden(), [TWIN_COLUMN]);

    let declaration = reviews_declaration();
    let over = over::Over {
        declaration: &declaration,
        database: "insight_datasets",
        table: "ds_reviews_1",
    };
    let over_a_dataset = comments_by_reviewer()
        .personal_records(
            &personal_metric("reviewer", "comments"),
            person(1),
            &september_week(),
            &people(),
            TableEngine::Other,
            Some(over),
        )
        .unwrap_or_else(|error| panic!("compiles: {error}"));

    assert!(!over_a_dataset.numbered());
    assert_eq!(over_a_dataset.hidden(), [RECORD_COLUMN]);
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
        merged_lines().personal_record_kinds(None),
        vec![
            (RECORD_TIME_COLUMN.to_owned(), ColumnKind::Date),
            ("author".to_owned(), ColumnKind::Text),
            ("lines".to_owned(), ColumnKind::Number),
        ]
    );
    assert_eq!(
        comments_by_reviewer().personal_record_kinds(Some(&declaration)),
        vec![
            (RECORD_TIME_COLUMN.to_owned(), ColumnKind::Date),
            ("reviewer".to_owned(), ColumnKind::Text),
            ("comments".to_owned(), ColumnKind::Number),
        ]
    );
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
        &personal_metric("author", "lines"),
        person(1),
        &september_week(),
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
    let declaration: crate::domain::kinds::dataset::declaration::Declaration =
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
