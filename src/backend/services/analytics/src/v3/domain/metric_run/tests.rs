use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::*;

fn answered(rows: &[Value]) -> RunResult {
    RunResult {
        columns: vec![BUCKET_COLUMN.to_owned(), "runs".to_owned()],
        rows: rows
            .iter()
            .map(|row| row.as_array().cloned().unwrap_or_default())
            .collect(),
        percents: Vec::new(),
        units: BTreeMap::new(),
        undated: None,
        clock: None,
        periods: None,
        reached_limit: false,
    }
}

#[test]
fn an_answer_labels_a_bucket_that_starts_before_the_range_with_the_day_the_range_starts() {
    let now = DateTime::parse_from_rfc3339("2026-09-10T15:00:00Z")
        .unwrap_or_else(|error| panic!("the instant parses: {error}"))
        .to_utc();
    let cases = [
        (
            "P7D",
            Grain::Week,
            [json!(["2026-08-31 00:00:00", 1]), json!(["2026-09-07", 2])],
            [json!(["2026-09-03 00:00:00", 1]), json!(["2026-09-07", 2])],
        ),
        (
            "P30D",
            Grain::Month,
            [json!(["2026-08-01", 1]), json!(["2026-09-01 00:00:00", 2])],
            [json!(["2026-08-11", 1]), json!(["2026-09-01 00:00:00", 2])],
        ),
        (
            "P7D",
            Grain::Day,
            [
                json!(["2026-09-03 00:00:00", 1]),
                json!(["2026-09-04 00:00:00", 2]),
            ],
            [
                json!(["2026-09-03 00:00:00", 1]),
                json!(["2026-09-04 00:00:00", 2]),
            ],
        ),
    ];

    for (token, grain, rows, labelled) in cases {
        let window = WindowRequest::parse(Some(token), None)
            .and_then(|request| request.resolve(now))
            .unwrap_or_else(|error| panic!("`{token}` resolves: {error}"))
            .grained(Some(grain));
        let mut result = answered(&rows);

        label_opening_bucket(&window, &mut result);

        assert_eq!(
            result.rows,
            answered(&labelled).rows,
            "{token} by {grain:?}"
        );
    }
}

#[test]
fn a_relabelled_opening_bucket_keeps_its_row_in_the_period_it_starts() {
    let now = DateTime::parse_from_rfc3339("2026-09-10T15:00:00Z")
        .unwrap_or_else(|error| panic!("the instant parses: {error}"))
        .to_utc();
    let window = WindowRequest::parse(Some("P30D"), None)
        .and_then(|request| request.resolve(now))
        .unwrap_or_else(|error| panic!("`P30D` resolves: {error}"))
        .grained(Some(Grain::Month));
    let cases = [
        (
            true,
            json!({ "periods": [
                { "start": "2026-08-01T00:00:00Z", "end": "2026-09-01T00:00:00Z", "complete": false, "row": 0 },
                { "start": "2026-09-01T00:00:00Z", "end": "2026-10-01T00:00:00Z", "complete": false, "row": 1 },
            ] }),
        ),
        (
            false,
            json!({ "period_rows": [
                { "start": "2026-08-01T00:00:00Z", "end": "2026-09-01T00:00:00Z", "complete": false, "rows": [0] },
                { "start": "2026-09-01T00:00:00Z", "end": "2026-10-01T00:00:00Z", "complete": false, "rows": [1] },
            ] }),
        ),
    ];

    for (one_row_per_period, periods) in cases {
        let mut result = answered(&[
            json!(["2026-08-01 00:00:00", 1]),
            json!(["2026-09-01 00:00:00", 2]),
        ]);

        bucketed(&window, now, &mut result, one_row_per_period);

        assert_eq!(
            result.rows,
            answered(&[
                json!(["2026-08-11 00:00:00", 1]),
                json!(["2026-09-01 00:00:00", 2]),
            ])
            .rows,
            "one row per period: {one_row_per_period}"
        );
        assert_eq!(
            serde_json::to_value(&result.periods).ok(),
            Some(periods),
            "one row per period: {one_row_per_period}"
        );
    }
}

#[test]
fn a_sparkline_row_cap_counts_the_periods_of_the_grain_the_metric_fixes() {
    let now = DateTime::parse_from_rfc3339("2026-09-10T15:00:00Z")
        .unwrap_or_else(|error| panic!("the instant parses: {error}"))
        .to_utc();
    let cases = [
        ("P7D", None, Some(8_000)),
        ("P7D", Some(Grain::Hour), Some(10_000)),
        ("P30D", Some(Grain::Month), Some(2_000)),
    ];

    for (token, pinned, cap) in cases {
        let request = WindowRequest::parse(Some(token), None)
            .unwrap_or_else(|error| panic!("`{token}` parses: {error}"));

        let read = RowCap::EachPeriod
            .over(&request, now, pinned)
            .unwrap_or_else(|error| panic!("`{token}` resolves: {error}"));

        assert_eq!(read, cap, "{token} pinned to {pinned:?}");
    }
}

#[tokio::test]
async fn a_composite_refuses_a_closed_child_table_before_it_reads_the_warehouse() {
    let definitions = crate::v3::store::definitions::memory::MemoryDefinitions::new();
    let datasets = crate::v3::store::datasets::memory::MemoryDatasets::at(Utc::now());
    let unreachable = insight_clickhouse::Client::new(insight_clickhouse::Config::new(
        "http://127.0.0.1:1",
        "insight",
    ));
    let runner = MetricRunner::for_tests(
        unreachable,
        crate::v3::domain::query::metric_query::People::new("identity"),
    );
    let child = json!({
        "table": "system.query_log",
        "group_by": ["user"],
        "fields": [
            { "column": "user", "type": "string", "as_name": "user" },
            { "column": "query_id", "type": "string", "agg": "count", "as_name": "queries" }
        ]
    });
    let composite = json!({
        "combine": { "a": "closed-child", "b": "closed-child" },
        "group_by": ["user"],
        "fields": [
            { "as_name": "a_queries", "field": "a.queries" },
            { "as_name": "b_queries", "field": "b.queries" },
            { "as_name": "queries", "add": ["a_queries", "b_queries"] }
        ]
    });
    for (name, body) in [("closed-child", &child), ("closed-composite", &composite)] {
        let id =
            DefinitionId::parse(name).unwrap_or_else(|error| panic!("`{name}` is an id: {error}"));
        definitions
            .seed(DefinitionKind::Metric, &id, body)
            .await
            .unwrap_or_else(|error| panic!("the store takes `{name}`: {error}"));
    }
    let runs = MetricRuns::new(&definitions, &runner, &datasets, "insight_datasets");
    let id = DefinitionId::parse("closed-composite")
        .unwrap_or_else(|error| panic!("the composite id parses: {error}"));
    let request = WindowRequest::parse(None, None)
        .unwrap_or_else(|error| panic!("an empty window parses: {error}"));

    let refused = runs.run(&id, &request).await;

    assert!(
        matches!(
            refused,
            Err(CustomError::Compile(MetricQueryError::OutsideScope(ref database))) if database == "system"
        ),
        "{refused:?}"
    );
}
