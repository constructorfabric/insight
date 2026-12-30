use serde_json::json;

use super::*;

fn metric() -> Metric {
    Metric::parse(json!({
        "dataset": "events",
        "fields": [
            { "field": "day", "type": "string", "as_name": "day" },
            { "field": "lines", "type": "int", "agg": "sum", "as_name": "total_lines" }
        ],
        "group_by": ["day"],
        "filters": []
    }))
    .unwrap_or_else(|error| panic!("the fixture parses: {error}"))
}

const CLOCKED: bool = true;
const CLOCKLESS: bool = false;

fn widget(value: serde_json::Value) -> Widget {
    serde_json::from_value(value).unwrap_or_else(|error| panic!("the fixture parses: {error}"))
}

#[test]
fn every_kind_that_draws_two_columns_checks_both() {
    for kind in ["line", "bar", "area"] {
        let drawn = widget(json!({
            "type": kind, "metric": "lines_per_day", "x": "day", "y": "total_lines"
        }));
        assert!(
            drawn.check_against(&metric(), CLOCKLESS).is_ok(),
            "{kind} draws its metric"
        );

        let wrong = widget(json!({
            "type": kind, "metric": "lines_per_day", "x": "day", "y": "lines"
        }));
        assert!(
            matches!(
                wrong.check_against(&metric(), CLOCKLESS),
                Err(WidgetError::UnknownColumn { .. })
            ),
            "{kind} refuses a column the metric has not got"
        );
    }
}

fn stacked_metric() -> Metric {
    Metric::parse(json!({
        "dataset": "runs",
        "fields": [
            { "field": "outcome", "type": "string", "as_name": "outcome" },
            { "agg": "count", "type": "int", "as_name": "runs" }
        ],
        "group_by": ["bucket", "outcome"],
        "filters": []
    }))
    .unwrap_or_else(|error| panic!("the fixture parses: {error}"))
}

#[test]
fn a_bar_stacks_by_a_column_its_metric_produces() {
    let drawn = widget(json!({
        "type": "bar", "metric": "runs_per_week", "x": "bucket", "y": "runs",
        "series": "outcome", "labels": true
    }));

    assert!(drawn.check_against(&stacked_metric(), CLOCKED).is_ok());
}

#[test]
fn a_bar_stacked_by_a_column_the_metric_does_not_produce_is_refused() {
    let drawn = widget(json!({
        "type": "bar", "metric": "runs_per_week", "x": "bucket", "y": "runs",
        "series": "severity"
    }));

    assert!(matches!(
        drawn.check_against(&stacked_metric(), CLOCKED),
        Err(WidgetError::UnknownColumn { ref column, .. }) if column == "severity"
    ));
}

#[test]
fn every_chart_that_writes_its_values_turns_them_off_with_a_flag_only() {
    let charts = [
        json!({ "type": "bar", "metric": "runs_per_week", "x": "bucket", "y": "runs" }),
        json!({ "type": "line", "metric": "runs_per_week", "x": "bucket", "y": "runs" }),
        json!({ "type": "area", "metric": "runs_per_week", "x": "bucket", "y": "runs" }),
        json!({ "type": "pie", "metric": "runs_per_week", "label": "outcome", "value": "runs" }),
        json!({ "type": "heatmap", "metric": "runs_per_week", "x": "bucket", "value": "runs" }),
        json!({ "type": "funnel", "metric": "runs_per_week", "stages": ["opened", "merged"] }),
    ];

    for chart in charts {
        for (labels, accepted) in [
            (json!(false), true),
            (json!("false"), false),
            (json!("on top"), false),
        ] {
            let mut body = chart.clone();
            body["labels"] = labels.clone();

            let parsed: Result<Widget, _> = serde_json::from_value(body);

            assert_eq!(parsed.is_ok(), accepted, "{chart} with labels {labels}");
        }
    }
}

#[test]
fn a_table_turns_off_its_row_numbers_with_a_flag_only() {
    for (row_numbers, accepted) in [
        (json!(false), true),
        (json!(true), true),
        (json!("false"), false),
        (json!(0), false),
    ] {
        let parsed: Result<Widget, _> = serde_json::from_value(json!({
            "type": "table", "metric": "lines_per_day", "columns": ["day", "total_lines"],
            "row_numbers": row_numbers
        }));

        assert_eq!(
            parsed.is_ok(),
            accepted,
            "a table with row_numbers {row_numbers}"
        );
    }
}

#[test]
fn a_bar_colours_its_series_values_with_named_tones_or_hex_colours() {
    let drawn = widget(json!({
        "type": "bar", "metric": "runs_per_week", "x": "bucket", "y": "runs",
        "series": "outcome",
        "colors": {
            "completed": "success", "gate_refused": "danger", "error": "warning",
            "submitted": "info", "aborted": "neutral", "queued": "#D97757", "skipped": "#00ff0a"
        }
    }));

    assert!(drawn.check_against(&stacked_metric(), CLOCKED).is_ok());
}

#[test]
fn a_bar_colour_that_is_neither_a_named_tone_nor_a_hex_colour_is_refused() {
    for color in [
        "green", "#00ff0", "#00ff000", "00ff00a", "#00fg00", "#0f0", " #00ff00",
    ] {
        let drawn = widget(json!({
            "type": "bar", "metric": "runs_per_week", "x": "bucket", "y": "runs",
            "series": "outcome", "colors": { "completed": color }
        }));

        assert!(
            matches!(
                drawn.check_against(&stacked_metric(), CLOCKED),
                Err(WidgetError::SeriesColor)
            ),
            "should refuse: {color:?}"
        );
    }

    let not_text: Result<Widget, _> = serde_json::from_value(json!({
        "type": "bar", "metric": "runs_per_week", "x": "bucket", "y": "runs",
        "series": "outcome", "colors": { "completed": 3 }
    }));
    assert!(not_text.is_err());
}

#[test]
fn a_stat_reads_one_value() {
    let drawn = widget(json!({
        "type": "stat", "metric": "lines_per_day", "value": "total_lines", "label": "Lines"
    }));

    assert!(drawn.check_against(&metric(), CLOCKLESS).is_ok());
}

fn parsed(body: serde_json::Value) -> Metric {
    Metric::parse(body).unwrap_or_else(|error| panic!("the fixture parses: {error}"))
}

fn total_metric() -> Metric {
    parsed(json!({
        "dataset": "events",
        "fields": [{ "field": "lines", "type": "int", "agg": "sum", "as_name": "total_lines" }],
        "filters": []
    }))
}

fn stat_of(value_of: &str) -> Widget {
    widget(json!({
        "type": "stat", "metric": "lines_per_day", "value": "total_lines", "value_of": value_of
    }))
}

#[test]
fn a_stat_shows_its_last_period_only_over_a_metric_with_a_clock() {
    let last_period = stat_of("last_period");

    assert!(last_period.check_against(&total_metric(), CLOCKED).is_ok());
    assert!(matches!(
        last_period.check_against(&total_metric(), CLOCKLESS),
        Err(WidgetError::PeriodsWithoutClock(ref named)) if named == "lines_per_day"
    ));
    assert!(
        stat_of("range")
            .check_against(&total_metric(), CLOCKLESS)
            .is_ok()
    );
}

fn sparkline_stat() -> Widget {
    widget(json!({
        "type": "stat", "metric": "lines_per_day", "value": "total_lines", "sparkline": true
    }))
}

#[test]
fn a_stat_draws_a_sparkline_only_over_a_metric_with_a_clock_that_answers_one_row_per_period() {
    assert!(
        sparkline_stat()
            .check_against(&total_metric(), CLOCKED)
            .is_ok()
    );
    assert!(matches!(
        sparkline_stat().check_against(&total_metric(), CLOCKLESS),
        Err(WidgetError::SparklineWithoutClock(ref named)) if named == "lines_per_day"
    ));
    assert!(matches!(
        sparkline_stat().check_against(&metric(), CLOCKED),
        Err(WidgetError::StatSparklineOfManyRows(ref named)) if named == "lines_per_day"
    ));
    assert!(
        stat_of("range").check_against(&metric(), CLOCKED).is_ok(),
        "a stat without a sparkline still reads a grouped metric"
    );
}

#[test]
fn a_stat_shows_its_last_period_only_over_a_metric_that_answers_one_row_per_period() {
    let refused = [
        ("grouped", metric()),
        (
            "limited",
            parsed(json!({
                "dataset": "events",
                "fields": [{ "field": "lines", "type": "int", "agg": "sum", "as_name": "total_lines" }],
                "limit": 5,
                "filters": []
            })),
        ),
        (
            "unaggregated",
            parsed(json!({
                "dataset": "events",
                "fields": [{ "field": "lines", "type": "int", "as_name": "total_lines" }],
                "filters": []
            })),
        ),
        (
            "grouped composite",
            parsed(json!({
                "combine": { "a": "lines-a", "b": "lines-b" },
                "group_by": ["team"],
                "fields": [
                    { "as_name": "total_lines", "field": "a.total_lines" },
                    { "as_name": "other_lines", "field": "b.total_lines" }
                ]
            })),
        ),
    ];

    for (case, metric) in refused {
        assert!(
            matches!(
                stat_of("last_period").check_against(&metric, CLOCKED),
                Err(WidgetError::PeriodsOfManyRows(ref named)) if named == "lines_per_day"
            ),
            "should refuse the last period of a {case} metric"
        );
        assert!(
            stat_of("range").check_against(&metric, CLOCKED).is_ok(),
            "should show the range of a {case} metric"
        );
    }

    let composite = parsed(json!({
        "combine": { "a": "lines-a", "b": "lines-b" },
        "fields": [
            { "as_name": "total_lines", "field": "a.total_lines" },
            { "as_name": "other_lines", "field": "b.total_lines" }
        ]
    }));
    assert!(
        stat_of("last_period")
            .check_against(&composite, CLOCKED)
            .is_ok(),
        "should show the last period of an ungrouped composite"
    );
}

#[test]
fn a_chart_can_author_the_bucket_injected_by_a_clocked_metric() {
    let drawn = widget(json!({
        "type": "line", "metric": "events_over_time", "x": "bucket", "y": "total_lines"
    }));

    assert!(drawn.check_against(&metric(), CLOCKED).is_ok());
}

#[test]
fn a_clockless_metric_has_no_bucket_to_draw() {
    let drawn = widget(json!({
        "type": "line", "metric": "lines_per_day", "x": "bucket", "y": "total_lines"
    }));

    assert!(matches!(
        drawn.check_against(&metric(), CLOCKLESS),
        Err(WidgetError::UnknownColumn { .. })
    ));
}

#[test]
fn a_stat_naming_nothing_the_metric_returns_is_refused() {
    let drawn = widget(json!({
        "type": "stat", "metric": "lines_per_day", "value": "lines"
    }));

    assert!(matches!(
        drawn.check_against(&metric(), CLOCKLESS),
        Err(WidgetError::UnknownColumn { .. })
    ));
}

#[test]
fn a_pie_reads_a_label_and_a_value() {
    let drawn = widget(json!({
        "type": "pie", "metric": "lines_per_day", "label": "day", "value": "total_lines"
    }));

    assert!(drawn.check_against(&metric(), CLOCKLESS).is_ok());
}

#[test]
fn a_pie_whose_label_is_not_a_column_is_refused() {
    let drawn = widget(json!({
        "type": "pie", "metric": "lines_per_day", "label": "author", "value": "total_lines"
    }));

    assert!(matches!(
        drawn.check_against(&metric(), CLOCKLESS),
        Err(WidgetError::UnknownColumn { .. })
    ));
}

#[test]
fn a_kind_the_renderer_does_not_have_is_not_a_widget() {
    let refused: Result<Widget, _> = serde_json::from_value(json!({
        "type": "sankey", "metric": "lines_per_day", "x": "day", "y": "total_lines"
    }));

    assert!(refused.is_err());
}

#[test]
fn a_line_naming_the_metrics_own_columns_is_accepted() {
    let widget = widget(json!({
        "type": "line", "metric": "lines_per_day", "x": "day", "y": "total_lines"
    }));

    assert!(widget.check_against(&metric(), CLOCKLESS).is_ok());
}

#[test]
fn a_line_naming_the_raw_field_instead_of_the_alias_is_refused() {
    let widget = widget(json!({
        "type": "line", "metric": "lines_per_day", "x": "day", "y": "lines"
    }));

    let Err(error) = widget.check_against(&metric(), CLOCKLESS) else {
        panic!("a column the metric does not produce must be refused");
    };

    let message = error.to_string();
    assert!(message.contains("`lines` is not a column"), "{message}");
    assert!(message.contains("day, total_lines"), "{message}");
}

#[test]
fn a_table_column_the_metric_does_not_produce_is_refused() {
    let widget = widget(json!({
        "type": "table", "metric": "lines_per_day", "columns": ["day", "author"]
    }));

    assert!(widget.check_against(&metric(), CLOCKLESS).is_err());
}

#[test]
fn a_table_naming_no_columns_is_refused() {
    let widget = widget(json!({ "type": "table", "metric": "lines_per_day" }));

    let refusal = widget.check_against(&metric(), CLOCKLESS);

    assert!(
        matches!(refusal, Err(WidgetError::NoColumns)),
        "an empty column list renders an empty table: {refusal:?}"
    );
}

#[test]
fn a_table_drawing_every_column_it_names_is_accepted() {
    let widget = widget(json!({
        "type": "table", "metric": "lines_per_day", "columns": ["day", "total_lines"]
    }));

    assert!(widget.check_against(&metric(), CLOCKLESS).is_ok());
}

fn detail() -> MetricQuery {
    serde_json::from_value(json!({
        "dataset": "events",
        "fields": [
            { "field": "day", "type": "string", "as_name": "day" },
            { "field": "lines", "type": "int", "as_name": "lines" }
        ]
    }))
    .unwrap_or_else(|error| panic!("the fixture parses: {error}"))
}

#[test]
fn a_detail_that_carries_the_column_a_bar_stands_for_is_accepted() {
    let drawn = widget(json!({
        "type": "bar", "metric": "lines_per_day", "detail": "line_events",
        "x": "day", "y": "total_lines"
    }));

    assert!(
        drawn
            .check_detail_against("line_events", &detail(), CLOCKLESS)
            .is_ok()
    );
}

#[test]
fn a_detail_without_the_column_a_bar_stands_for_is_refused() {
    let drawn = widget(json!({
        "type": "bar", "metric": "lines_per_day", "detail": "line_events",
        "x": "author", "y": "total_lines"
    }));

    assert!(matches!(
        drawn.check_detail_against("line_events", &detail(), CLOCKLESS),
        Err(WidgetError::DetailLacksColumn { ref column, ref detail, .. })
            if column == "author" && detail == "line_events"
    ));
}

fn bare_detail() -> MetricQuery {
    serde_json::from_value(json!({
        "dataset": "events",
        "fields": [{ "field": "lines", "type": "int", "as_name": "lines" }]
    }))
    .unwrap_or_else(|error| panic!("the fixture parses: {error}"))
}

fn drilled(mut body: serde_json::Value) -> serde_json::Value {
    body["metric"] = json!("lines_per_day");
    body["detail"] = json!("line_events");
    body
}

#[test]
fn a_widget_that_a_click_does_not_narrow_takes_any_detail() {
    let cases = [
        json!({ "type": "stat", "value": "total_lines" }),
        json!({ "type": "table", "columns": ["day", "total_lines"] }),
        json!({ "type": "funnel", "stages": ["day", "total_lines"] }),
    ];

    for body in cases {
        let body = drilled(body);

        assert!(
            widget(body.clone())
                .check_detail_against("line_events", &bare_detail(), CLOCKLESS)
                .is_ok(),
            "should accept: {body}"
        );
    }
}

#[test]
fn a_scatter_with_a_label_or_a_series_narrows_its_detail_by_those_alone() {
    let by_label = widget(json!({
        "type": "scatter", "metric": "per_day", "detail": "line_events",
        "x": "total_lines", "y": "authors", "label": "day"
    }));
    let unnamed = widget(json!({
        "type": "scatter", "metric": "per_day", "detail": "line_events",
        "x": "total_lines", "y": "authors"
    }));

    assert!(
        by_label
            .check_detail_against("line_events", &detail(), CLOCKLESS)
            .is_ok()
    );
    assert!(matches!(
        unnamed.check_detail_against("line_events", &detail(), CLOCKLESS),
        Err(WidgetError::DetailLacksColumn { ref column, .. }) if column == "total_lines"
    ));
}

#[test]
fn a_chart_over_time_needs_a_detail_a_window_can_bucket() {
    let drawn = widget(json!({
        "type": "line", "metric": "events_over_time", "detail": "line_events",
        "x": "bucket", "y": "total_lines"
    }));

    assert!(
        drawn
            .check_detail_against("line_events", &detail(), CLOCKED)
            .is_ok()
    );
    assert!(matches!(
        drawn.check_detail_against("line_events", &detail(), CLOCKLESS),
        Err(WidgetError::DetailLacksColumn { .. })
    ));
}

#[test]
fn a_widget_names_its_detail_beside_its_metric_and_once_when_they_are_one() {
    let two = json!({ "type": "bar", "metric": "m", "detail": "d", "x": "a", "y": "b" });
    let one = json!({ "type": "bar", "metric": "m", "detail": "m", "x": "a", "y": "b" });

    assert_eq!(
        refers_to(&two),
        vec![
            Reference::new(DefinitionKind::Metric, "m"),
            Reference::new(DefinitionKind::Metric, "d"),
        ]
    );
    assert_eq!(
        refers_to(&one),
        vec![Reference::new(DefinitionKind::Metric, "m")]
    );
}

#[test]
fn renaming_a_metric_follows_it_into_the_detail() {
    let before = json!({ "type": "bar", "metric": "m", "detail": "old", "x": "a", "y": "b" });

    let after = rename_reference(before, "old", "new");

    assert_eq!(after["detail"], "new");
    assert_eq!(after["metric"], "m");
}

#[test]
fn a_bar_stacks_to_a_hundred_percent_only_by_a_series() {
    let by_outcome = widget(json!({
        "type": "bar", "metric": "runs_per_week", "x": "bucket", "y": "runs",
        "series": "outcome", "stack": "percent"
    }));
    let by_nothing = widget(json!({
        "type": "bar", "metric": "runs_per_week", "x": "bucket", "y": "runs",
        "stack": "percent"
    }));

    assert!(by_outcome.check_against(&stacked_metric(), CLOCKED).is_ok());
    assert!(matches!(
        by_nothing.check_against(&stacked_metric(), CLOCKED),
        Err(WidgetError::StackWithoutSeries)
    ));
}

#[test]
fn a_line_and_an_area_draw_one_line_per_value_of_a_series_the_metric_produces() {
    for kind in ["line", "area"] {
        let by_outcome = widget(json!({
            "type": kind, "metric": "runs_per_week", "x": "bucket", "y": "runs",
            "series": "outcome"
        }));
        let by_severity = widget(json!({
            "type": kind, "metric": "runs_per_week", "x": "bucket", "y": "runs",
            "series": "severity"
        }));

        assert!(
            by_outcome.check_against(&stacked_metric(), CLOCKED).is_ok(),
            "{kind} draws a series its metric produces"
        );
        assert!(
            matches!(
                by_severity.check_against(&stacked_metric(), CLOCKED),
                Err(WidgetError::UnknownColumn { ref column, .. }) if column == "severity"
            ),
            "{kind} refuses a series its metric does not produce"
        );
    }
}

#[test]
fn the_options_of_a_chart_are_accepted_in_their_shape() {
    let accepted = [
        json!({ "type": "stat", "metric": "m", "value": "runs", "compare": {} }),
        json!({ "type": "stat", "metric": "m", "value": "runs", "compare": { "better": "lower" } }),
        json!({ "type": "stat", "metric": "m", "value": "runs", "compare": { "better": "neutral" } }),
        json!({ "type": "stat", "metric": "m", "value": "runs", "value_of": "range" }),
        json!({ "type": "stat", "metric": "m", "value": "runs", "value_of": "last_period",
                "compare": {} }),
        json!({ "type": "stat", "metric": "m", "value": "runs", "sparkline": true }),
        json!({ "type": "stat", "metric": "m", "value": "runs", "sparkline": false }),
        json!({ "type": "bar", "metric": "m", "x": "outcome", "y": "runs", "horizontal": true }),
        json!({ "type": "line", "metric": "m", "x": "bucket", "y": "runs",
                "target": { "value": 15, "label": "Goal" } }),
        json!({ "type": "area", "metric": "m", "x": "bucket", "y": "runs",
                "target": { "value": 2.5 } }),
        json!({ "type": "bar", "metric": "m", "x": "outcome", "y": "runs",
                "target": { "value": 15 } }),
    ];

    for body in accepted {
        let drawn: Result<Widget, _> = serde_json::from_value(body.clone());
        assert!(drawn.is_ok(), "should accept: {body}");
    }
}

#[test]
fn an_option_out_of_its_shape_is_not_a_widget() {
    let refused = [
        json!({ "type": "stat", "metric": "m", "value": "runs", "compare": true }),
        json!({ "type": "stat", "metric": "m", "value": "runs", "compare": { "better": "up" } }),
        json!({ "type": "stat", "metric": "m", "value": "runs", "compare": { "worse": "lower" } }),
        json!({ "type": "stat", "metric": "m", "value": "runs", "value_of": "last_week" }),
        json!({ "type": "stat", "metric": "m", "value": "runs", "value_of": true }),
        json!({ "type": "stat", "metric": "m", "value": "runs", "sparkline": "yes" }),
        json!({ "type": "bar", "metric": "m", "x": "outcome", "y": "runs", "horizontal": "yes" }),
        json!({ "type": "bar", "metric": "m", "x": "outcome", "y": "runs", "series": "a",
                "stack": "absolute" }),
        json!({ "type": "line", "metric": "m", "x": "bucket", "y": "runs",
                "target": { "value": "high" } }),
        json!({ "type": "line", "metric": "m", "x": "bucket", "y": "runs",
                "target": { "label": "Goal" } }),
        json!({ "type": "area", "metric": "m", "x": "bucket", "y": "runs",
                "target": { "value": 1, "colour": "red" } }),
    ];

    for body in refused {
        let drawn: Result<Widget, _> = serde_json::from_value(body.clone());
        assert!(drawn.is_err(), "should refuse: {body}");
    }
}

fn funnel_metric() -> Metric {
    Metric::parse(json!({
        "dataset": "reviews",
        "fields": [
            { "agg": "count", "type": "int", "as_name": "opened" },
            { "agg": "count", "type": "int", "as_name": "reviewed" },
            { "agg": "count", "type": "int", "as_name": "merged" }
        ],
        "filters": []
    }))
    .unwrap_or_else(|error| panic!("the fixture parses: {error}"))
}

#[test]
fn each_new_kind_draws_the_columns_its_metric_produces() {
    let accepted = [
        json!({ "type": "heatmap", "metric": "m", "x": "outcome", "y": "bucket", "value": "runs" }),
        json!({ "type": "heatmap", "metric": "m", "x": "bucket", "value": "runs" }),
        json!({ "type": "treemap", "metric": "m", "label": "outcome", "value": "runs" }),
        json!({ "type": "treemap", "metric": "m", "label": "outcome", "value": "runs",
                "group": "bucket" }),
        json!({ "type": "scatter", "metric": "m", "x": "runs", "y": "runs" }),
        json!({ "type": "scatter", "metric": "m", "x": "bucket", "y": "runs", "size": "runs",
                "series": "outcome", "label": "outcome" }),
    ];

    for body in accepted {
        assert!(
            widget(body.clone())
                .check_against(&stacked_metric(), CLOCKED)
                .is_ok(),
            "should accept: {body}"
        );
    }
}

#[test]
fn each_column_a_new_kind_names_must_be_one_its_metric_produces() {
    let refused = [
        json!({ "type": "heatmap", "metric": "m", "x": "outcome", "y": "team", "value": "runs" }),
        json!({ "type": "heatmap", "metric": "m", "x": "outcome", "y": "bucket", "value": "team" }),
        json!({ "type": "treemap", "metric": "m", "label": "outcome", "value": "runs",
                "group": "team" }),
        json!({ "type": "scatter", "metric": "m", "x": "runs", "y": "runs", "size": "team" }),
        json!({ "type": "scatter", "metric": "m", "x": "runs", "y": "runs", "series": "team" }),
        json!({ "type": "scatter", "metric": "m", "x": "runs", "y": "runs", "label": "team" }),
        json!({ "type": "funnel", "metric": "m", "stages": ["runs", "team"] }),
    ];

    for body in refused {
        let checked = widget(body.clone()).check_against(&stacked_metric(), CLOCKED);
        assert!(
            matches!(checked, Err(WidgetError::UnknownColumn { ref column, .. }) if column == "team"),
            "should refuse: {body}: {checked:?}"
        );
    }
}

#[test]
fn a_heatmap_without_y_is_a_calendar_drawn_by_the_bucket() {
    let by_outcome = widget(json!({
        "type": "heatmap", "metric": "m", "x": "outcome", "value": "runs"
    }));

    assert!(matches!(
        by_outcome.check_against(&stacked_metric(), CLOCKED),
        Err(WidgetError::CalendarNotByBucket(ref column)) if column == "outcome"
    ));
}

#[test]
fn a_funnel_draws_two_to_twelve_stages_from_one_row() {
    let two = widget(json!({ "type": "funnel", "metric": "m", "stages": ["opened", "merged"] }));
    let three = widget(json!({
        "type": "funnel", "metric": "m", "stages": ["opened", "reviewed", "merged"]
    }));

    assert!(two.check_against(&funnel_metric(), CLOCKLESS).is_ok());
    assert!(three.check_against(&funnel_metric(), CLOCKLESS).is_ok());

    for count in [0, 1, 13] {
        let stages: Vec<String> = (0..count).map(|stage| format!("stage_{stage}")).collect();
        let drawn = widget(json!({ "type": "funnel", "metric": "m", "stages": stages }));

        assert!(
            matches!(
                drawn.check_against(&funnel_metric(), CLOCKLESS),
                Err(WidgetError::FunnelStages(named)) if named == count
            ),
            "should refuse {count} stages"
        );
    }
}

#[test]
fn a_funnel_names_each_stage_once() {
    let drawn = widget(json!({
        "type": "funnel", "metric": "m", "stages": ["opened", "merged", "opened"]
    }));

    assert!(matches!(
        drawn.check_against(&funnel_metric(), CLOCKLESS),
        Err(WidgetError::RepeatedStage(ref stage)) if stage == "opened"
    ));
}

#[test]
fn a_detail_must_hold_every_column_that_a_click_narrows_by() {
    let cases: &[fn(&str) -> serde_json::Value] = &[
        |column| json!({ "type": "line", "x": column, "y": "total_lines" }),
        |column| json!({ "type": "line", "x": "day", "y": "total_lines", "series": column }),
        |column| json!({ "type": "bar", "x": "day", "y": "total_lines", "series": column }),
        |column| json!({ "type": "area", "x": "day", "y": "total_lines", "series": column }),
        |column| json!({ "type": "heatmap", "x": column, "y": "day", "value": "total_lines" }),
        |column| json!({ "type": "heatmap", "x": "day", "y": column, "value": "total_lines" }),
        |column| json!({ "type": "pie", "label": column, "value": "total_lines" }),
        |column| json!({ "type": "treemap", "label": column, "value": "total_lines" }),
        |column| json!({ "type": "treemap", "label": "day", "group": column, "value": "total_lines" }),
        |column| json!({ "type": "scatter", "x": column, "y": "day" }),
        |column| json!({ "type": "scatter", "x": "day", "y": column }),
        |column| json!({ "type": "scatter", "x": "day", "y": "day", "label": column }),
        |column| json!({ "type": "scatter", "x": "day", "y": "day", "series": column }),
    ];

    for case in cases {
        let lacking = drilled(case("author"));
        let holding = drilled(case("day"));

        assert!(
            matches!(
                widget(lacking.clone()).check_detail_against("line_events", &detail(), CLOCKLESS),
                Err(WidgetError::DetailLacksColumn { ref column, .. }) if column == "author"
            ),
            "should refuse: {lacking}"
        );
        assert!(
            widget(holding.clone())
                .check_detail_against("line_events", &detail(), CLOCKLESS)
                .is_ok(),
            "should accept: {holding}"
        );
    }
}

fn table_metric_kinds() -> Vec<(String, ColumnKind)> {
    let query: MetricQuery = serde_json::from_value(json!({
        "table": "deploys",
        "time": { "column": "finished_at" },
        "fields": [
            { "column": "repo", "type": "string", "as_name": "repo" },
            { "column": "repo", "type": "string", "agg": "max", "as_name": "last_repo" },
            { "column": "repo", "type": "string", "agg": "count", "as_name": "deploys" },
            { "column": "lines", "type": "int", "agg": "sum", "as_name": "lines" },
            { "column": "minutes", "type": "float", "agg": "avg", "as_name": "minutes" },
            { "divide": ["lines", "deploys"], "type": "float", "as_name": "lines_per_deploy" }
        ],
        "group_by": ["repo"]
    }))
    .unwrap_or_else(|error| panic!("the fixture parses: {error}"));

    query.column_kinds(None, CLOCKED)
}

fn dataset_metric_kinds() -> Vec<(String, ColumnKind)> {
    let declaration: Declaration = serde_json::from_value(json!({
        "title": "Pull requests",
        "fields": [
            { "name": "author", "path": "author", "type": "string" },
            { "name": "merged", "path": "merged", "type": "bool" },
            { "name": "opened_at", "path": "opened_at", "type": "datetime" },
            { "name": "lines", "path": "lines", "type": "int" },
            { "name": "review_hours", "path": "review_hours", "type": "float" }
        ]
    }))
    .unwrap_or_else(|error| panic!("the declaration parses: {error}"));
    let query: MetricQuery = serde_json::from_value(json!({
        "dataset": "pull_requests",
        "fields": [
            { "field": "author", "type": "int", "as_name": "author" },
            { "field": "merged", "type": "int", "as_name": "merged" },
            { "field": "opened_at", "type": "string", "agg": "max", "as_name": "last_opened" },
            { "field": "lines", "type": "string", "as_name": "lines" },
            { "field": "review_hours", "type": "float", "agg": "avg", "as_name": "review_hours" },
            { "field": "author", "type": "string", "agg": "count", "as_name": "authors" }
        ]
    }))
    .unwrap_or_else(|error| panic!("the fixture parses: {error}"));

    query.column_kinds(Some(&declaration), CLOCKLESS)
}

#[test]
fn a_stat_draws_a_column_only_when_that_column_is_a_number() {
    let table = table_metric_kinds();
    let dataset = dataset_metric_kinds();
    let cases = [
        ("table", "repo", Some("text")),
        ("table", "last_repo", Some("text")),
        ("table", "bucket", Some("a date")),
        ("table", "deploys", None),
        ("table", "lines", None),
        ("table", "minutes", None),
        ("table", "lines_per_deploy", None),
        ("dataset", "author", Some("text")),
        ("dataset", "merged", Some("text")),
        ("dataset", "last_opened", Some("a date")),
        ("dataset", "lines", None),
        ("dataset", "review_hours", None),
        ("dataset", "authors", None),
    ];

    for (source, value, refused_as) in cases {
        let kinds = if source == "table" { &table } else { &dataset };
        let drawn = widget(json!({ "type": "stat", "metric": source, "value": value }));
        let outcome = drawn.check_kinds(kinds);

        match refused_as {
            None => assert!(
                outcome.is_ok(),
                "should draw `{value}` of the {source} metric: {outcome:?}"
            ),
            Some(expected) => assert!(
                matches!(
                    &outcome,
                    Err(WidgetError::StatNotANumber { column, metric, kind })
                        if column == value && metric == source && *kind == expected
                ),
                "should refuse `{value}` of the {source} metric as {expected}: {outcome:?}"
            ),
        }
    }
}

#[test]
fn the_number_rule_reaches_only_a_stat() {
    let kinds = table_metric_kinds();
    let drawn = [
        json!({ "type": "table", "metric": "m", "columns": ["repo", "last_repo"] }),
        json!({ "type": "line", "metric": "m", "x": "bucket", "y": "last_repo" }),
        json!({ "type": "bar", "metric": "m", "x": "repo", "y": "last_repo" }),
        json!({ "type": "area", "metric": "m", "x": "bucket", "y": "last_repo" }),
        json!({ "type": "pie", "metric": "m", "label": "repo", "value": "last_repo" }),
        json!({ "type": "heatmap", "metric": "m", "x": "bucket", "value": "last_repo" }),
        json!({ "type": "funnel", "metric": "m", "stages": ["repo", "last_repo"] }),
        json!({ "type": "treemap", "metric": "m", "label": "repo", "value": "last_repo" }),
        json!({ "type": "scatter", "metric": "m", "x": "repo", "y": "last_repo" }),
    ];

    for body in drawn {
        let outcome = widget(body.clone()).check_kinds(&kinds);

        assert!(outcome.is_ok(), "should not judge by type: {body}");
    }
}

async fn stored_lines_per_day() -> crate::v3::store::definitions::memory::MemoryDefinitions {
    let store = crate::v3::store::definitions::memory::MemoryDefinitions::new();
    let name = DefinitionId::parse("lines_per_day")
        .unwrap_or_else(|error| panic!("the name parses: {error}"));
    store
        .seed(
            DefinitionKind::Metric,
            &name,
            &json!({
                "table": "events",
                "fields": [{ "column": "lines", "type": "int", "agg": "sum", "as_name": "total" }]
            }),
        )
        .await
        .unwrap_or_else(|error| panic!("the store accepts it: {error}"));
    store
}

#[tokio::test]
async fn a_description_is_one_line_of_1_to_160_characters() {
    let store = stored_lines_per_day().await;
    let datasets = crate::v3::store::datasets::memory::MemoryDatasets::at(chrono::Utc::now());
    let cases = [
        (None, true),
        (Some(json!(null)), true),
        (Some(json!("Merge commits excluded")), true),
        (Some(json!("é".repeat(160))), true),
        (Some(json!(" Merge commits excluded ")), true),
        (Some(json!("")), false),
        (Some(json!("   ")), false),
        (Some(json!("a".repeat(161))), false),
        (Some(json!("First line\nsecond line")), false),
        (Some(json!("First line\u{2028}second line")), false),
        (Some(json!(7)), false),
    ];

    for (description, accepted) in cases {
        let mut body = json!({ "type": "stat", "metric": "lines_per_day", "value": "total" });
        if let Some(given) = description {
            body["description"] = given;
        }

        let checked = check(&body, &store, &datasets).await;

        if accepted {
            assert!(checked.is_ok(), "should accept: {body}: {checked:?}");
        } else {
            assert!(
                matches!(checked, Err(KindError::Widget(WidgetError::Description))),
                "should refuse: {body}: {checked:?}"
            );
        }
    }
}

async fn stored_team_metrics() -> crate::v3::store::definitions::memory::MemoryDefinitions {
    let store = crate::v3::store::definitions::memory::MemoryDefinitions::new();
    let fields = json!([
        { "column": "team", "type": "string", "as_name": "team" },
        { "agg": "count", "type": "int", "as_name": "commits" },
        { "column": "seats_used", "type": "int", "agg": "max", "as_name": "seats_used" },
        { "column": "seats_bought", "type": "int", "agg": "max", "as_name": "seats_bought" },
        { "column": "author", "type": "string", "agg": "max", "as_name": "last_author" }
    ]);
    let metrics = [
        (
            "per_team",
            json!({ "table": "events", "time": { "column": "occurred_at" }, "fields": fields, "group_by": ["team"] }),
        ),
        (
            "per_team_untimed",
            json!({ "table": "events", "fields": fields, "group_by": ["team"] }),
        ),
        (
            "per_team_top",
            json!({ "table": "events", "time": { "column": "occurred_at" }, "fields": fields, "group_by": ["team"], "limit": 10 }),
        ),
        (
            "commit_lines",
            json!({
                "table": "events",
                "time": { "column": "occurred_at" },
                "fields": [
                    { "column": "sha", "type": "string", "as_name": "sha" },
                    { "column": "lines", "type": "int", "as_name": "lines" }
                ]
            }),
        ),
        (
            "per_tier",
            json!({
                "table": "events",
                "time": { "column": "occurred_at" },
                "fields": [
                    { "column": "tier", "type": "int", "as_name": "tier" },
                    { "agg": "count", "type": "int", "as_name": "commits" },
                    { "column": "lines", "type": "int", "agg": "sum", "as_name": "lines" },
                    { "as_name": "lines_per_commit", "type": "float", "divide": ["lines", "commits"] }
                ],
                "group_by": ["tier"]
            }),
        ),
    ];

    for (named, body) in metrics {
        let name =
            DefinitionId::parse(named).unwrap_or_else(|error| panic!("the name parses: {error}"));
        store
            .seed(DefinitionKind::Metric, &name, &body)
            .await
            .unwrap_or_else(|error| panic!("the store accepts it: {error}"));
    }
    store
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Accepted,
    Shape,
    NotANumber,
    Unknown,
    Maximum,
    BesideBucket,
    NoClock,
    Limited,
    NotAggregated,
}

fn verdict_of(checked: &Result<(), KindError>) -> Option<Verdict> {
    Some(match checked {
        Ok(()) => Verdict::Accepted,
        Err(KindError::Widget(WidgetError::Shape(_))) => Verdict::Shape,
        Err(KindError::Widget(WidgetError::NotANumber { .. })) => Verdict::NotANumber,
        Err(KindError::Widget(WidgetError::UnknownColumn { .. })) => Verdict::Unknown,
        Err(KindError::Widget(WidgetError::ProgressMaximum)) => Verdict::Maximum,
        Err(KindError::Widget(WidgetError::SparklineBesideBucket)) => Verdict::BesideBucket,
        Err(KindError::Widget(WidgetError::SparklineWithoutClock(_))) => Verdict::NoClock,
        Err(KindError::Widget(WidgetError::SparklineOfLimitedRows(_))) => Verdict::Limited,
        Err(KindError::Widget(WidgetError::SparklineNotAggregated { .. })) => {
            Verdict::NotAggregated
        }
        Err(_) => return None,
    })
}

#[tokio::test]
async fn a_table_draws_a_number_column_as_a_sparkline_or_a_progress_bar_only_where_it_can() {
    let store = stored_team_metrics().await;
    let datasets = crate::v3::store::datasets::memory::MemoryDatasets::at(chrono::Utc::now());
    let sparkline = json!({ "column": "commits", "show": "sparkline" });
    let cases = [
        (
            "per_team",
            json!([
                "team",
                "commits",
                sparkline,
                { "column": "seats_used", "show": "progress", "of": "seats_bought" },
                { "column": "commits", "show": "progress", "of": 100 }
            ]),
            Verdict::Accepted,
        ),
        (
            "per_team_untimed",
            json!(["team", { "column": "seats_used", "show": "progress", "of": "seats_bought" }]),
            Verdict::Accepted,
        ),
        (
            "per_team",
            json!(["team", { "column": "commits", "show": "badge" }]),
            Verdict::Shape,
        ),
        (
            "per_team",
            json!([{ "column": "commits", "show": "sparkline", "of": 3 }]),
            Verdict::Shape,
        ),
        (
            "per_team",
            json!([{ "column": "commits", "show": "progress" }]),
            Verdict::Shape,
        ),
        (
            "per_team",
            json!([{ "column": "last_author", "show": "sparkline" }]),
            Verdict::NotANumber,
        ),
        (
            "per_team",
            json!([{ "column": "team", "show": "progress", "of": 10 }]),
            Verdict::NotANumber,
        ),
        (
            "per_team",
            json!([{ "column": "seats_used", "show": "progress", "of": "team" }]),
            Verdict::NotANumber,
        ),
        (
            "per_team",
            json!([{ "column": "seats_used", "show": "progress", "of": "seats" }]),
            Verdict::Unknown,
        ),
        (
            "per_team",
            json!([{ "column": "seats", "show": "sparkline" }]),
            Verdict::Unknown,
        ),
        (
            "per_team",
            json!([{ "column": "commits", "show": "progress", "of": 0 }]),
            Verdict::Maximum,
        ),
        (
            "per_team",
            json!([{ "column": "commits", "show": "progress", "of": -5 }]),
            Verdict::Maximum,
        ),
        (
            "per_team",
            json!(["bucket", "team", sparkline]),
            Verdict::BesideBucket,
        ),
        (
            "per_team_untimed",
            json!(["team", sparkline]),
            Verdict::NoClock,
        ),
        ("per_team_top", json!(["team", sparkline]), Verdict::Limited),
    ];

    for (metric, columns, expected) in cases {
        let body = json!({ "type": "table", "metric": metric, "columns": columns });

        let checked = check(&body, &store, &datasets).await;

        assert_eq!(verdict_of(&checked), Some(expected), "{body}: {checked:?}");
    }
}

#[tokio::test]
async fn a_sparkline_draws_an_aggregated_field_of_a_metric_that_groups_its_rows() {
    let store = stored_team_metrics().await;
    let datasets = crate::v3::store::datasets::memory::MemoryDatasets::at(chrono::Utc::now());
    let cases = [
        (
            "per_team",
            json!([{ "column": "team", "show": "sparkline" }]),
            Verdict::NotAggregated,
        ),
        (
            "commit_lines",
            json!(["sha", { "column": "lines", "show": "sparkline" }]),
            Verdict::NotAggregated,
        ),
        (
            "per_tier",
            json!([{ "column": "tier", "show": "sparkline" }]),
            Verdict::NotAggregated,
        ),
        (
            "per_tier",
            json!([
                "tier",
                { "column": "commits", "show": "sparkline" },
                { "column": "lines_per_commit", "show": "sparkline" }
            ]),
            Verdict::Accepted,
        ),
    ];

    for (metric, columns, expected) in cases {
        let body = json!({ "type": "table", "metric": metric, "columns": columns });

        let checked = check(&body, &store, &datasets).await;

        assert_eq!(verdict_of(&checked), Some(expected), "{body}: {checked:?}");
    }
}

fn deploys(fields: &serde_json::Value, repo: &str) -> serde_json::Value {
    json!({
        "table": "deploys",
        "time": { "column": "created_at" },
        "fields": fields,
        "filters": [{ "column": "repo", "type": "string", "op": "eq", "value": repo }]
    })
}

async fn stored_deploy_metrics() -> crate::v3::store::definitions::memory::MemoryDefinitions {
    let store = stored_team_metrics().await;
    let repo = json!({ "column": "repo", "type": "string", "as_name": "repo" });
    let environment =
        json!({ "column": "environment", "type": "string", "as_name": "environment" });
    let metrics = [
        (
            "daily_deploys",
            json!({
                "table": "deploys",
                "time": { "column": "created_at" },
                "fields": [{ "agg": "count", "type": "int", "as_name": "deploys" }]
            }),
        ),
        (
            "app_deploys",
            deploys(&json!([repo, environment]), "example/app"),
        ),
        (
            "api_deploys",
            deploys(&json!([repo, environment]), "example/api"),
        ),
        (
            "web_deploys",
            deploys(&json!([repo, environment]), "example/web"),
        ),
        (
            "reordered",
            deploys(&json!([environment, repo]), "example/web"),
        ),
        (
            "retyped",
            deploys(
                &json!([{ "column": "repo", "type": "int", "as_name": "repo" }, environment]),
                "example/web",
            ),
        ),
        ("narrower", deploys(&json!([repo]), "example/web")),
        (
            "undated",
            json!({ "table": "deploys", "fields": [repo, environment] }),
        ),
        (
            "per_team_combined",
            json!({
                "combine": { "a": "per_team", "b": "per_team_untimed" },
                "group_by": ["team"],
                "fields": [
                    { "as_name": "a_commits", "field": "a.commits" },
                    { "as_name": "b_commits", "field": "b.commits" }
                ]
            }),
        ),
    ];

    for (named, body) in metrics {
        let name =
            DefinitionId::parse(named).unwrap_or_else(|error| panic!("the name parses: {error}"));
        store
            .seed(DefinitionKind::Metric, &name, &body)
            .await
            .unwrap_or_else(|error| panic!("the store accepts it: {error}"));
    }
    store
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetailVerdict<'a> {
    Accepted,
    Count(usize),
    Repeated(&'a str),
    Composite(&'a str),
    Lacks(&'a str),
    Differs {
        first: &'a str,
        other: &'a str,
        column: &'a str,
    },
    Missing,
    Shape,
}

fn detail_verdict(checked: &Result<(), KindError>) -> Option<DetailVerdict<'_>> {
    Some(match checked {
        Ok(()) => DetailVerdict::Accepted,
        Err(KindError::Widget(WidgetError::DetailCount(count))) => DetailVerdict::Count(*count),
        Err(KindError::Widget(WidgetError::RepeatedDetail(named))) => {
            DetailVerdict::Repeated(named)
        }
        Err(KindError::Widget(WidgetError::CompositeDetail(named))) => {
            DetailVerdict::Composite(named)
        }
        Err(KindError::Widget(WidgetError::DetailLacksColumn { detail, .. })) => {
            DetailVerdict::Lacks(detail)
        }
        Err(KindError::Widget(WidgetError::DetailsDiffer(differ))) => DetailVerdict::Differs {
            first: &differ.first,
            other: &differ.other,
            column: &differ.column,
        },
        Err(KindError::Widget(WidgetError::NoMetric(_))) => DetailVerdict::Missing,
        Err(KindError::Widget(WidgetError::Shape(_))) => DetailVerdict::Shape,
        Err(_) => return None,
    })
}

#[tokio::test]
async fn a_detail_names_one_to_four_plain_metrics_that_answer_the_same_columns() {
    let store = stored_deploy_metrics().await;
    let datasets = crate::v3::store::datasets::memory::MemoryDatasets::at(chrono::Utc::now());
    let cases = [
        (json!("app_deploys"), DetailVerdict::Accepted),
        (json!(["app_deploys"]), DetailVerdict::Accepted),
        (
            json!(["app_deploys", "api_deploys"]),
            DetailVerdict::Accepted,
        ),
        (
            json!(["app_deploys", "api_deploys", "web_deploys", "reordered"]),
            DetailVerdict::Differs {
                first: "app_deploys",
                other: "reordered",
                column: "repo",
            },
        ),
        (json!([]), DetailVerdict::Count(0)),
        (
            json!([
                "app_deploys",
                "api_deploys",
                "web_deploys",
                "narrower",
                "undated"
            ]),
            DetailVerdict::Count(5),
        ),
        (
            json!(["app_deploys", "api_deploys", "app_deploys"]),
            DetailVerdict::Repeated("app_deploys"),
        ),
        (
            json!(["app_deploys", "per_team_combined"]),
            DetailVerdict::Composite("per_team_combined"),
        ),
        (
            json!(["app_deploys", "undated"]),
            DetailVerdict::Lacks("undated"),
        ),
        (
            json!(["app_deploys", "retyped"]),
            DetailVerdict::Differs {
                first: "app_deploys",
                other: "retyped",
                column: "repo",
            },
        ),
        (
            json!(["app_deploys", "narrower"]),
            DetailVerdict::Differs {
                first: "app_deploys",
                other: "narrower",
                column: "environment",
            },
        ),
        (
            json!(["app_deploys", "never_stored"]),
            DetailVerdict::Missing,
        ),
        (json!(["app_deploys", 7]), DetailVerdict::Shape),
    ];

    for (detail, expected) in cases {
        let body = json!({
            "type": "heatmap", "metric": "daily_deploys", "x": "bucket", "value": "deploys",
            "detail": detail
        });

        let checked = check(&body, &store, &datasets).await;

        assert_eq!(
            detail_verdict(&checked),
            Some(expected),
            "{body}: {checked:?}"
        );
    }
}

#[tokio::test]
async fn detail_metrics_that_show_a_column_with_other_settings_are_refused() {
    let store = stored_deploy_metrics().await;
    let datasets = crate::v3::store::datasets::memory::MemoryDatasets::at(chrono::Utc::now());
    let differs = |other| DetailVerdict::Differs {
        first: "lead",
        other,
        column: "lead",
    };
    let cases = [
        ("lead", json!({}), DetailVerdict::Repeated("lead")),
        ("lead_twin", json!({}), DetailVerdict::Accepted),
        (
            "lead_in_hours",
            json!({ "unit": "h" }),
            differs("lead_in_hours"),
        ),
        (
            "lead_as_percent",
            json!({ "percent": true }),
            differs("lead_as_percent"),
        ),
        (
            "exact_lead",
            json!({ "exact": true }),
            differs("exact_lead"),
        ),
        (
            "lead_in_euros",
            json!({ "money": { "currency": "EUR" } }),
            differs("lead_in_euros"),
        ),
    ];
    for (named, settings, _) in &cases {
        let mut field = json!({ "column": "lead_time", "type": "int", "as_name": "lead" });
        if let (Some(field), Some(settings)) = (field.as_object_mut(), settings.as_object()) {
            field.extend(settings.clone());
        }
        let name =
            DefinitionId::parse(named).unwrap_or_else(|error| panic!("the name parses: {error}"));
        store
            .seed(
                DefinitionKind::Metric,
                &name,
                &deploys(&json!([field]), "example/app"),
            )
            .await
            .unwrap_or_else(|error| panic!("the store accepts it: {error}"));
    }

    for (named, _, expected) in cases {
        let body = json!({
            "type": "heatmap", "metric": "daily_deploys", "x": "bucket", "value": "deploys",
            "detail": ["lead", named]
        });

        let checked = check(&body, &store, &datasets).await;

        assert_eq!(
            detail_verdict(&checked),
            Some(expected),
            "{body}: {checked:?}"
        );
    }
}

#[test]
fn a_widget_names_every_metric_of_its_detail_list_once_and_renames_each() {
    let listed = json!({
        "type": "bar", "metric": "m", "detail": ["a", "m", "b"], "x": "x", "y": "y"
    });

    assert_eq!(
        refers_to(&listed),
        vec![
            Reference::new(DefinitionKind::Metric, "m"),
            Reference::new(DefinitionKind::Metric, "a"),
            Reference::new(DefinitionKind::Metric, "b"),
        ]
    );

    let renamed = rename_reference(listed, "b", "c");

    assert_eq!(renamed["detail"], json!(["a", "m", "c"]));
    assert_eq!(renamed["metric"], "m");
    assert_eq!(
        rename_reference(renamed, "m", "n")["detail"],
        json!(["a", "n", "c"])
    );
}

#[test]
fn the_drilldown_reads_the_detail_list_else_the_drawn_metric() {
    let cases = [
        (json!({ "metric": "m" }), vec!["m"]),
        (json!({ "metric": "m", "detail": "d" }), vec!["d"]),
        (
            json!({ "metric": "m", "detail": ["a", "b"] }),
            vec!["a", "b"],
        ),
        (json!({ "metric": "m", "detail": [] }), vec!["m"]),
        (json!({}), Vec::new()),
    ];

    for (body, expected) in cases {
        assert_eq!(drilled_metrics(&body), expected, "{body}");
    }
}
