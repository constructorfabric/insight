use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, TimeZone as _, Utc};

use super::*;

fn utc(year: i32, month: u32, day: u32, hour: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, 0, 0)
        .single()
        .unwrap_or_else(|| panic!("{year}-{month}-{day}T{hour} is one instant"))
}

fn range(token: &str) -> RequestedRange {
    RequestedRange::parse(token).unwrap_or_else(|error| panic!("`{token}` parses: {error}"))
}

fn resolve(token: &str, now: DateTime<Utc>) -> Window {
    range(token)
        .resolve(now)
        .unwrap_or_else(|error| panic!("`{token}` resolves: {error}"))
}

fn bounds(window: &Window) -> Bounds {
    match window {
        Window::Unwindowed => Bounds::Unbounded,
        Window::Requested { bounds, .. } => *bounds,
    }
}

fn asked(window: &Window) -> AskedRange {
    match window {
        Window::Unwindowed => panic!("a resolved range is a requested window"),
        Window::Requested { asked, .. } => *asked,
    }
}

fn cap(token: &str) -> MaximumRange {
    MaximumRange::parse(token).unwrap_or_else(|error| panic!("`{token}` parses: {error}"))
}

#[test]
fn supported_tokens_choose_their_distinct_window_and_grain() {
    let now = utc(2026, 9, 10, 15);
    let cases = [
        ("PDC", utc(2026, 9, 9, 0), utc(2026, 9, 10, 0), Grain::Hour),
        ("P7D", utc(2026, 9, 3, 15), now, Grain::Day),
        ("P30D", utc(2026, 8, 11, 15), now, Grain::Day),
        ("PMC", utc(2026, 8, 1, 0), utc(2026, 9, 1, 0), Grain::Day),
        ("PQC", utc(2026, 4, 1, 0), utc(2026, 7, 1, 0), Grain::Week),
        ("P1Y", utc(2025, 9, 10, 15), now, Grain::Month),
    ];

    for (token, from, to, grain) in cases {
        let resolved = resolve(token, now);

        assert_eq!(bounds(&resolved), Bounds::Finite { from, to }, "{token}");
        assert_eq!(resolved.grain(), Some(grain), "{token}");
    }
}

#[test]
fn a_previous_day_window_is_yesterday_by_the_clock_not_by_the_newest_row() {
    let resolved = resolve("PDC", utc(2026, 9, 14, 9));

    assert_eq!(
        bounds(&resolved),
        Bounds::Finite {
            from: utc(2026, 9, 13, 0),
            to: utc(2026, 9, 14, 0),
        }
    );
}

#[test]
fn a_rolling_window_ends_now_rather_than_at_the_newest_row() {
    let now = utc(2026, 9, 14, 9);

    let resolved = resolve("P7D", now);

    assert_eq!(
        bounds(&resolved),
        Bounds::Finite {
            from: utc(2026, 9, 7, 9),
            to: now,
        }
    );
}

#[test]
fn a_window_past_the_end_of_the_data_stays_empty_rather_than_sliding_back() {
    let newest_row = utc(2026, 9, 11, 5);

    let resolved = resolve("PDC", utc(2026, 9, 14, 9));

    let Bounds::Finite { from, .. } = bounds(&resolved) else {
        panic!("a previous-day window is finite");
    };
    assert!(
        from > newest_row,
        "the window starts after the newest row, so it selects nothing"
    );
}

#[test]
fn all_time_is_unbounded_but_month_bucketed() {
    let resolved = resolve("inf", utc(2026, 9, 10, 15));

    assert_eq!(bounds(&resolved), Bounds::Unbounded);
    assert_eq!(resolved.grain(), Some(Grain::Month));
}

#[test]
fn explicit_intervals_are_canonical_increasing_dates_with_span_grains() {
    let now = utc(2026, 9, 10, 15);
    let cases = [
        ("2026-09-01/2026-09-02", Grain::Hour),
        ("2026-08-01/2026-09-01", Grain::Day),
        ("2026-06-01/2026-09-01", Grain::Week),
        ("2026-01-01/2026-09-01", Grain::Month),
    ];

    for (token, grain) in cases {
        let resolved = resolve(token, now);
        assert_eq!(resolved.grain(), Some(grain), "{token}");
    }

    for invalid in [
        "P14D",
        "2026-09-01",
        "2026-09-01/2026-09-01",
        "2026-09-02/2026-09-01",
        "2026-02-30/2026-03-01",
        "2026-9-1/2026-09-02",
        "2026-09-01/2026-09-02/2026-09-03",
    ] {
        assert!(
            RequestedRange::parse(invalid).is_err(),
            "should reject {invalid}"
        );
    }
}

#[test]
fn maximum_ranges_accept_positive_days_months_and_years_only() {
    for valid in ["P1D", "P31D", "P1M", "P12M", "P1Y"] {
        assert!(MaximumRange::parse(valid).is_ok(), "should accept {valid}");
    }
    for invalid in [
        "",
        "P0D",
        "P-1D",
        "PT24H",
        "P1W",
        "P1.5D",
        "P999999999999999999999D",
    ] {
        assert!(
            MaximumRange::parse(invalid).is_err(),
            "should reject {invalid}"
        );
    }
}

#[test]
fn maximum_range_accepts_its_exact_boundary_and_rejects_wider_or_unbounded() {
    let now = utc(2026, 9, 10, 15);
    let month = cap("P1M");
    let exact = resolve("2026-02-01/2026-03-01", now);
    let wider = resolve("2026-01-31/2026-03-01", now);
    let unbounded = resolve("inf", now);

    assert!(month.allows(asked(&exact)));
    assert!(!month.allows(asked(&wider)));
    assert!(!month.allows(asked(&unbounded)));
}

#[test]
fn a_window_decoded_from_a_cursor_is_capped_by_the_bounds_it_reads() {
    let year = Bounds::Finite {
        from: utc(2025, 9, 1, 0),
        to: utc(2026, 9, 1, 0),
    };
    let month = Bounds::Finite {
        from: utc(2026, 8, 1, 0),
        to: utc(2026, 9, 1, 0),
    };
    let written = serde_json::json!({
        "Requested": { "bounds": year, "grain": null, "asked": month }
    });

    let decoded: Window = serde_json::from_value(written)
        .unwrap_or_else(|error| panic!("the written window decodes: {error}"));

    assert!(
        !cap("P1M").allows(asked(&decoded)),
        "should refuse a year that a cursor says a reader asked for as a month"
    );
}

#[test]
fn a_window_narrowed_to_a_bucket_reads_and_is_capped_by_the_part_inside_the_range() {
    let now = utc(2026, 9, 10, 15);
    let half_year = resolve("2026-01-01/2026-07-01", now);
    let cases = [
        (
            "a bucket inside the range",
            utc(2026, 3, 1, 0),
            utc(2026, 4, 1, 0),
            utc(2026, 3, 1, 0),
            utc(2026, 4, 1, 0),
        ),
        (
            "a bucket that starts before the range",
            utc(2025, 12, 29, 0),
            utc(2026, 1, 5, 0),
            utc(2026, 1, 1, 0),
            utc(2026, 1, 5, 0),
        ),
    ];

    for (case, start, end, from, to) in cases {
        let Some(narrowed) = half_year.clone().within(start, end) else {
            panic!("{case}: the bucket meets the range");
        };

        assert_eq!(bounds(&narrowed), Bounds::Finite { from, to }, "{case}");
        assert!(
            cap("P31D").allows(asked(&narrowed)),
            "{case}: the cap applies to the narrowed bounds"
        );
    }
    assert!(
        half_year
            .within(utc(2026, 7, 1, 0), utc(2026, 8, 1, 0))
            .is_none(),
        "should refuse a bucket past the range"
    );
}

#[test]
fn a_grain_starts_a_bucket_only_at_its_own_boundary_and_ends_it_one_step_later() {
    let cases = [
        (Grain::Hour, utc(2026, 9, 3, 7), true, utc(2026, 9, 3, 8)),
        (Grain::Day, utc(2026, 9, 3, 0), true, utc(2026, 9, 4, 0)),
        (Grain::Day, utc(2026, 9, 3, 7), false, utc(2026, 9, 4, 7)),
        (Grain::Week, utc(2026, 8, 31, 0), true, utc(2026, 9, 7, 0)),
        (Grain::Week, utc(2026, 9, 1, 0), false, utc(2026, 9, 8, 0)),
        (Grain::Month, utc(2026, 1, 1, 0), true, utc(2026, 2, 1, 0)),
        (
            Grain::Month,
            utc(2026, 1, 31, 0),
            false,
            utc(2026, 2, 28, 0),
        ),
    ];

    for (grain, instant, starts, end) in cases {
        assert_eq!(grain.starts(instant), starts, "{grain:?} at {instant}");
        assert_eq!(grain.end(instant), Some(end), "{grain:?} after {instant}");
    }
}

#[test]
fn a_request_naming_no_range_asks_for_the_legacy_window() {
    let requested = WindowRequest::parse(None, None)
        .unwrap_or_else(|error| panic!("an empty request parses: {error}"));

    let window = requested
        .resolve(utc(2026, 9, 10, 15))
        .unwrap_or_else(|error| panic!("an empty request resolves: {error}"));

    assert_eq!(window, Window::legacy());
    assert!(matches!(window, Window::Unwindowed));
}

#[test]
fn a_request_that_wants_a_total_keeps_the_window_and_drops_the_bucket() {
    let now = utc(2026, 9, 10, 15);
    let requested = WindowRequest::parse(Some("P7D"), Some(false))
        .unwrap_or_else(|error| panic!("the request parses: {error}"));

    let window = requested
        .resolve(now)
        .unwrap_or_else(|error| panic!("the request resolves: {error}"));

    assert_eq!(
        bounds(&window),
        Bounds::Finite {
            from: utc(2026, 9, 3, 15),
            to: now,
        }
    );
    assert_eq!(window.grain(), None);
    assert!(matches!(window, Window::Requested { .. }));
}

#[test]
fn a_request_refuses_a_range_nobody_offers() {
    assert_eq!(
        WindowRequest::parse(Some("P14D"), None),
        Err(WindowError::Range("P14D".to_owned()))
    );
}

fn previous(token: Option<&str>, bucketed: Option<bool>) -> Result<WindowRequest, WindowError> {
    WindowRequest::parse(token, bucketed)
        .unwrap_or_else(|error| panic!("`{token:?}` parses: {error}"))
        .previous()
}

#[test]
fn a_previous_rolling_or_custom_period_is_as_long_as_the_window_and_ends_where_it_begins() {
    let now = utc(2026, 9, 10, 15);
    let cases = [
        ("PDC", utc(2026, 9, 8, 0), utc(2026, 9, 9, 0)),
        ("P7D", utc(2026, 8, 27, 15), utc(2026, 9, 3, 15)),
        ("P30D", utc(2026, 7, 12, 15), utc(2026, 8, 11, 15)),
        ("P1Y", utc(2024, 9, 10, 15), utc(2025, 9, 10, 15)),
        (
            "2026-09-01/2026-09-04",
            utc(2026, 8, 29, 0),
            utc(2026, 9, 1, 0),
        ),
        (
            "2026-11-01/2026-12-01",
            utc(2026, 10, 2, 0),
            utc(2026, 11, 1, 0),
        ),
    ];

    for (token, from, to) in cases {
        let window = previous(Some(token), None)
            .and_then(|requested| requested.resolve(now))
            .unwrap_or_else(|error| panic!("`{token}` has a previous period: {error}"));

        assert_eq!(bounds(&window), Bounds::Finite { from, to }, "{token}");
        assert_eq!(window.grain(), resolve(token, now).grain(), "{token}");
    }
}

#[test]
fn a_previous_calendar_period_is_the_whole_month_or_quarter_before() {
    let cases = [
        (
            "PMC",
            utc(2026, 12, 2, 9),
            utc(2026, 10, 1, 0),
            utc(2026, 11, 1, 0),
        ),
        (
            "PMC",
            utc(2026, 11, 15, 9),
            utc(2026, 9, 1, 0),
            utc(2026, 10, 1, 0),
        ),
        (
            "PMC",
            utc(2026, 3, 10, 9),
            utc(2026, 1, 1, 0),
            utc(2026, 2, 1, 0),
        ),
        (
            "PMC",
            utc(2028, 4, 10, 9),
            utc(2028, 2, 1, 0),
            utc(2028, 3, 1, 0),
        ),
        (
            "PMC",
            utc(2028, 3, 5, 9),
            utc(2028, 1, 1, 0),
            utc(2028, 2, 1, 0),
        ),
        (
            "PMC",
            utc(2027, 1, 5, 9),
            utc(2026, 11, 1, 0),
            utc(2026, 12, 1, 0),
        ),
        (
            "PQC",
            utc(2027, 5, 10, 9),
            utc(2026, 10, 1, 0),
            utc(2027, 1, 1, 0),
        ),
        (
            "PQC",
            utc(2026, 12, 2, 9),
            utc(2026, 4, 1, 0),
            utc(2026, 7, 1, 0),
        ),
        (
            "PQC",
            utc(2028, 4, 10, 9),
            utc(2027, 10, 1, 0),
            utc(2028, 1, 1, 0),
        ),
        (
            "PQC",
            utc(2026, 2, 10, 9),
            utc(2025, 7, 1, 0),
            utc(2025, 10, 1, 0),
        ),
    ];

    for (token, now, from, to) in cases {
        let window = previous(Some(token), None)
            .and_then(|requested| requested.resolve(now))
            .unwrap_or_else(|error| panic!("`{token}` has a previous period: {error}"));

        assert_eq!(
            bounds(&window),
            Bounds::Finite { from, to },
            "{token} at {now}"
        );
        assert_eq!(
            window.grain(),
            resolve(token, now).grain(),
            "{token} at {now}"
        );
    }
}

#[test]
fn a_previous_period_keeps_the_choice_to_answer_one_total() {
    let window = previous(Some("P7D"), Some(false))
        .and_then(|requested| requested.resolve(utc(2026, 9, 10, 15)))
        .unwrap_or_else(|error| panic!("the request resolves: {error}"));

    assert_eq!(window.grain(), None);
}

#[test]
fn a_previous_period_needs_a_bounded_range_to_move_back() {
    for token in [None, Some("inf")] {
        assert_eq!(
            previous(token, None),
            Err(WindowError::NoPreviousPeriod),
            "should refuse: {token:?}"
        );
    }
}

const RANGE_GRAINS: &str =
    include_str!("../../../../../../../../frontend/src/lib/custom/range-grains.json");

#[derive(Debug, Deserialize)]
struct RangeGrains {
    presets: BTreeMap<String, String>,
    interval_days: Vec<IntervalGrain>,
}

#[derive(Debug, Deserialize)]
struct IntervalGrain {
    days: i64,
    grain: String,
}

fn grain_name(grain: Grain) -> &'static str {
    match grain {
        Grain::Hour => "hour",
        Grain::Day => "day",
        Grain::Week => "week",
        Grain::Month => "month",
    }
}

#[test]
fn the_browser_reads_the_grain_the_service_buckets_each_range_by() {
    let grains: RangeGrains = serde_json::from_str(RANGE_GRAINS)
        .unwrap_or_else(|error| panic!("range-grains.json parses: {error}"));

    let parsed: BTreeSet<&str> = PRESETS.iter().map(|(token, _)| *token).collect();
    let read: BTreeSet<&str> = grains.presets.keys().map(String::as_str).collect();
    assert_eq!(
        read, parsed,
        "range-grains.json lists each preset the service parses"
    );
    for (token, preset) in PRESETS {
        assert_eq!(grain_name(preset.grain()), grains.presets[token], "{token}");
    }

    let Some(widest) = grains.interval_days.last() else {
        panic!("range-grains.json lists interval grains");
    };
    for days in 1..=400 {
        let read = grains
            .interval_days
            .iter()
            .find(|edge| days <= edge.days)
            .unwrap_or(widest);
        assert_eq!(grain_name(grain_for_days(days)), read.grain, "{days} days");
    }
}

#[test]
fn a_grid_starts_at_the_first_bucket_its_window_holds_whole() {
    let now = utc(2026, 9, 10, 15);
    let cases = [
        ("PDC", utc(2026, 9, 9, 0), 24, 24),
        ("P7D", utc(2026, 9, 4, 0), 7, 8),
        ("P30D", utc(2026, 8, 12, 0), 30, 31),
        ("PMC", utc(2026, 8, 1, 0), 31, 31),
        ("PQC", utc(2026, 4, 6, 0), 13, 14),
        ("P1Y", utc(2025, 10, 1, 0), 12, 13),
    ];

    for (token, from, buckets, rows_per_series) in cases {
        let resolved = resolve(token, now);
        let grid = resolved
            .grid()
            .unwrap_or_else(|error| panic!("`{token}` has a grid: {error}"))
            .unwrap_or_else(|| panic!("`{token}` is bounded and bucketed"));

        assert_eq!(grid.from, from, "{token} starts at its first whole bucket");
        assert_eq!(grid.buckets, buckets, "{token}");
        assert_eq!(
            grid.rows_per_series, rows_per_series,
            "{token} counts a first bucket that the range holds only in part"
        );
    }
}

#[test]
fn a_bucket_that_starts_before_the_range_is_labelled_with_the_day_the_range_starts() {
    let now = utc(2026, 9, 10, 15);
    let cases = [
        ("P7D", Grain::Week, utc(2026, 8, 31, 0), utc(2026, 9, 3, 0)),
        ("P7D", Grain::Week, utc(2026, 9, 7, 0), utc(2026, 9, 7, 0)),
        (
            "P30D",
            Grain::Month,
            utc(2026, 8, 1, 0),
            utc(2026, 8, 11, 0),
        ),
        ("P7D", Grain::Day, utc(2026, 9, 3, 0), utc(2026, 9, 3, 0)),
        ("P7D", Grain::Hour, utc(2026, 9, 3, 15), utc(2026, 9, 3, 15)),
    ];

    for (token, grain, bucket, label) in cases {
        let window = resolve(token, now).grained(Some(grain));

        assert_eq!(window.label_of(bucket), label, "{token} by {grain:?}");
    }
    assert_eq!(
        resolve("inf", now).label_of(utc(2026, 8, 31, 0)),
        utc(2026, 8, 31, 0)
    );
}

#[test]
fn only_a_bounded_bucketed_window_has_a_grid() {
    let now = utc(2026, 9, 10, 15);

    for window in [
        resolve("inf", now),
        resolve("P7D", now).unbucketed(),
        Window::legacy(),
    ] {
        assert_eq!(window.grid(), Ok(None), "{window:?}");
    }
}

#[test]
fn a_filled_answer_gives_each_period_of_its_window_its_own_row() {
    let now = utc(2026, 9, 10, 15);

    for token in ["PDC", "P7D", "P30D", "PMC", "PQC", "P1Y"] {
        let window = resolve(token, now);
        let Some(grid) = window
            .grid()
            .unwrap_or_else(|error| panic!("`{token}` has a grid: {error}"))
        else {
            panic!("`{token}` is bounded and bucketed");
        };
        let partial = grid.rows_per_series > grid.buckets;
        let mut start = if partial {
            grid.grain.back(grid.from, 1)
        } else {
            Some(grid.from)
        };
        let mut buckets = Vec::new();
        while let Some(at) = start.filter(|at| *at < grid.to) {
            buckets.push(Some(at));
            start = grid.grain.end(at);
        }

        let periods = window
            .periods(now, &buckets)
            .unwrap_or_else(|| panic!("`{token}` lists its periods"));

        assert_eq!(
            u32::try_from(buckets.len()).ok(),
            Some(grid.rows_per_series),
            "{token}"
        );
        let rows: Vec<Option<usize>> = periods.iter().map(Period::row).collect();
        assert_eq!(
            rows,
            (0..buckets.len()).map(Some).collect::<Vec<_>>(),
            "{token}: each row of a filled answer starts its own period"
        );
    }
}
