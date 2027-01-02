use chrono::{DateTime, Months, Utc};

use super::*;
use crate::v3::domain::query::time_window::{RequestedRange, WindowRequest, moment};

const PINNED_NOW: &str = "2026-11-18T15:30:00Z";

fn resolve(token: &str, now: DateTime<Utc>) -> Window {
    RequestedRange::parse(token)
        .and_then(|range| range.resolve(now))
        .unwrap_or_else(|error| panic!("`{token}` resolves: {error}"))
}

fn at(text: &str) -> DateTime<Utc> {
    text.parse()
        .unwrap_or_else(|error| panic!("`{text}` is an instant: {error}"))
}

fn periods_at(window: &Window, now: DateTime<Utc>, buckets: &[&str]) -> Vec<Period> {
    let buckets: Vec<Option<DateTime<Utc>>> = buckets.iter().map(|bucket| moment(bucket)).collect();

    window
        .periods(now, &buckets)
        .unwrap_or_else(|| panic!("{window:?} lists its periods at {now}"))
}

#[test]
fn the_periods_of_a_range_cover_it_in_whole_buckets_without_a_gap() {
    let tokens = [
        "PDC",
        "P7D",
        "P30D",
        "PMC",
        "PQC",
        "P1Y",
        "2026-02-27/2026-02-28",
        "2026-09-01/2026-09-04",
        "2026-06-17/2026-09-01",
        "2025-11-15/2026-02-20",
    ];
    let nows = [
        PINNED_NOW,
        "2026-11-16T00:00:00Z",
        "2026-11-22T23:00:00Z",
        "2026-10-01T00:00:00Z",
        "2027-01-01T00:00:00Z",
        "2028-02-29T23:59:59.999Z",
        "2026-03-01T00:00:00.001Z",
    ];

    for token in tokens {
        for now in nows.map(at) {
            let window = resolve(token, now);
            let Window::Requested {
                bounds: Bounds::Finite { from, to },
                grain: Some(grain),
                ..
            } = window
            else {
                panic!("`{token}` resolves to a bounded, bucketed window");
            };
            let periods = periods_at(&window, now, &[]);
            let case = format!("{token} at {now}");

            let (Some(first), Some(last)) = (periods.first(), periods.last()) else {
                panic!("{case}: a bounded range has periods");
            };
            assert!(
                first.start <= from && from < first.end,
                "{case}: the first period holds the start"
            );
            assert!(
                last.start < to && to <= last.end,
                "{case}: the last period holds the end"
            );
            for pair in periods.windows(2) {
                assert_eq!(
                    pair[0].end, pair[1].start,
                    "{case}: the periods leave no gap"
                );
            }
            for period in &periods {
                assert!(
                    grain.starts(period.start) && grain.starts(period.end),
                    "{case}: {period:?} is one {grain:?} bucket"
                );
            }
        }
    }
}

#[test]
fn each_range_has_its_complete_periods_at_a_pinned_now() {
    let now = at(PINNED_NOW);
    let cases = [
        (
            "PDC",
            24,
            "2026-11-17T00:00:00Z",
            "2026-11-18T00:00:00Z",
            24,
        ),
        ("P7D", 8, "2026-11-12T00:00:00Z", "2026-11-18T00:00:00Z", 6),
        (
            "P30D",
            31,
            "2026-10-20T00:00:00Z",
            "2026-11-18T00:00:00Z",
            29,
        ),
        (
            "PMC",
            31,
            "2026-10-01T00:00:00Z",
            "2026-11-01T00:00:00Z",
            31,
        ),
        (
            "PQC",
            14,
            "2026-07-06T00:00:00Z",
            "2026-09-28T00:00:00Z",
            12,
        ),
        (
            "P1Y",
            13,
            "2025-12-01T00:00:00Z",
            "2026-11-01T00:00:00Z",
            11,
        ),
        (
            "2026-10-01/2026-10-03",
            2,
            "2026-10-01T00:00:00Z",
            "2026-10-03T00:00:00Z",
            2,
        ),
    ];

    for (token, listed, first, last, complete) in cases {
        let periods = periods_at(&resolve(token, now), now, &[]);
        let whole: Vec<&Period> = periods.iter().filter(|period| period.complete).collect();

        assert_eq!(periods.len(), listed, "{token}");
        assert_eq!(whole.len(), complete, "{token}");
        assert_eq!(
            whole.first().map(|period| period.start),
            Some(at(first)),
            "{token}"
        );
        assert_eq!(
            whole.last().map(|period| period.end),
            Some(at(last)),
            "{token}"
        );
    }
}

fn completeness(token: &str, now: &str) -> Vec<(DateTime<Utc>, bool)> {
    let now = at(now);

    periods_at(&resolve(token, now), now, &[])
        .iter()
        .map(|period| (period.start, period.complete))
        .collect()
}

type Completeness = &'static [(&'static str, bool)];

#[test]
fn a_day_is_complete_only_once_it_has_ended_though_the_range_runs_past_it() {
    let cases: [(&str, &str, Completeness); 3] = [
        (
            "2026-11-15/2026-11-20",
            PINNED_NOW,
            &[
                ("2026-11-15T00:00:00Z", true),
                ("2026-11-16T00:00:00Z", true),
                ("2026-11-17T00:00:00Z", true),
                ("2026-11-18T00:00:00Z", false),
                ("2026-11-19T00:00:00Z", false),
            ],
        ),
        (
            "2026-12-01/2026-12-04",
            PINNED_NOW,
            &[
                ("2026-12-01T00:00:00Z", false),
                ("2026-12-02T00:00:00Z", false),
                ("2026-12-03T00:00:00Z", false),
            ],
        ),
        (
            "2026-11-15/2026-11-18",
            "2026-11-18T00:00:00Z",
            &[
                ("2026-11-15T00:00:00Z", true),
                ("2026-11-16T00:00:00Z", true),
                ("2026-11-17T00:00:00Z", true),
            ],
        ),
    ];

    for (token, now, expected) in cases {
        let expected: Vec<(DateTime<Utc>, bool)> = expected
            .iter()
            .map(|(start, complete)| (at(start), *complete))
            .collect();

        assert_eq!(completeness(token, now), expected, "{token} at {now}");
    }
}

#[test]
fn an_hour_of_today_is_complete_only_once_it_has_ended() {
    let today = completeness("2026-11-18/2026-11-19", PINNED_NOW);
    let complete: Vec<DateTime<Utc>> = today
        .iter()
        .filter(|(_, complete)| *complete)
        .map(|(start, _)| *start)
        .collect();

    assert_eq!(today.len(), 24);
    assert_eq!(complete.len(), 15);
    assert_eq!(complete.first(), Some(&at("2026-11-18T00:00:00Z")));
    assert_eq!(
        complete.last(),
        Some(&at("2026-11-18T14:00:00Z")),
        "the hour from 15:00 ends after 15:30"
    );
}

#[test]
fn a_period_lists_every_row_of_its_bucket_in_the_order_of_the_run() {
    let now = at(PINNED_NOW);
    let buckets = [
        "2026-11-12 00:00:00",
        "2026-11-17 00:00:00",
        "not a moment",
        "2026-11-12 00:00:00",
    ];

    let periods = periods_at(&resolve("P7D", now), now, &buckets);
    let rows: Vec<(DateTime<Utc>, &[usize])> = periods
        .iter()
        .filter(|period| !period.rows.is_empty())
        .map(|period| (period.start, period.rows.as_slice()))
        .collect();

    assert_eq!(
        rows,
        [
            (at("2026-11-12T00:00:00Z"), [0, 3].as_slice()),
            (at("2026-11-17T00:00:00Z"), [1].as_slice())
        ]
    );
}

#[test]
fn all_time_runs_from_the_bucket_of_the_earliest_row_up_to_now() {
    let now = at(PINNED_NOW);
    let all_time = resolve("inf", now);

    let periods = periods_at(&all_time, now, &["2026-10-01", "2026-08-01", "2026-11-01"]);
    let listed: Vec<(DateTime<Utc>, bool, Option<usize>)> = periods
        .iter()
        .map(|period| (period.start, period.complete, period.row()))
        .collect();

    assert_eq!(
        listed,
        [
            (at("2026-08-01T00:00:00Z"), true, Some(1)),
            (at("2026-09-01T00:00:00Z"), true, None),
            (at("2026-10-01T00:00:00Z"), true, Some(0)),
            (at("2026-11-01T00:00:00Z"), false, Some(2)),
        ]
    );
    assert_eq!(periods_at(&all_time, now, &[]), [], "no rows, no periods");
}

#[test]
fn a_range_with_more_periods_than_the_cap_keeps_the_most_recent_ones() {
    let now = at(PINNED_NOW);
    let cap = usize::try_from(MAX_PERIODS).unwrap_or_else(|error| panic!("the cap: {error}"));
    let months_before = |start: &str, count: u32| {
        at(start)
            .checked_sub_months(Months::new(count))
            .unwrap_or_else(|| panic!("{count} months before {start} is a date"))
            .format("%Y-%m-%d")
            .to_string()
    };
    let all_time = resolve("inf", now);
    let since = |earliest: String| (all_time.clone(), vec![earliest, "2026-11-01".to_owned()]);
    let cases = [
        (
            "all time, as many months as the cap",
            since(months_before("2026-11-01T00:00:00Z", MAX_PERIODS - 1)),
            "2026-11-01T00:00:00Z",
        ),
        (
            "all time, one month more than the cap",
            since(months_before("2026-11-01T00:00:00Z", MAX_PERIODS)),
            "2026-11-01T00:00:00Z",
        ),
        (
            "all time, from a row in the year 1001",
            since("1001-01-01".to_owned()),
            "2026-11-01T00:00:00Z",
        ),
        (
            "a range of months that ends on a month",
            (resolve("1800-01-01/2026-11-01", now), Vec::new()),
            "2026-10-01T00:00:00Z",
        ),
    ];

    for (case, (window, buckets), last_start) in cases {
        let buckets: Vec<&str> = buckets.iter().map(String::as_str).collect();
        let periods = periods_at(&window, now, &buckets);

        let (Some(first), Some(last)) = (periods.first(), periods.last()) else {
            panic!("{case}: the range has periods");
        };
        assert_eq!(periods.len(), cap, "{case}");
        assert_eq!(
            last.start,
            at(last_start),
            "{case}: the last period holds the end"
        );
        assert_eq!(
            first.start.format("%Y-%m-%d").to_string(),
            months_before(last_start, MAX_PERIODS - 1),
            "{case}: the cap counts back from the last period"
        );
        for pair in periods.windows(2) {
            assert_eq!(
                pair[0].end, pair[1].start,
                "{case}: the periods leave no gap"
            );
        }
    }
}

#[test]
fn a_capped_range_still_names_the_row_of_its_last_period() {
    let now = at(PINNED_NOW);
    let all_time = resolve("inf", now);

    let periods = periods_at(&all_time, now, &["1001-01-01", "2026-10-01", "2026-11-01"]);
    let rows: Vec<(DateTime<Utc>, bool, Option<usize>)> = periods
        .iter()
        .rev()
        .take(2)
        .map(|period| (period.start, period.complete, period.row()))
        .collect();

    assert_eq!(
        rows,
        [
            (at("2026-11-01T00:00:00Z"), false, Some(2)),
            (at("2026-10-01T00:00:00Z"), true, Some(1)),
        ]
    );
}

#[test]
fn a_total_and_a_run_without_a_range_list_no_periods() {
    let now = at(PINNED_NOW);
    let total = WindowRequest::parse(Some("P7D"), Some(false))
        .and_then(|requested| requested.resolve(now))
        .unwrap_or_else(|error| panic!("a total resolves: {error}"));

    assert_eq!(total.periods(now, &[]), None);
    assert_eq!(Window::legacy().periods(now, &[]), None);
}
