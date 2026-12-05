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
