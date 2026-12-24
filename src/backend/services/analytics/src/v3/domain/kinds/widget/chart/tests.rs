use serde_json::json;

use super::super::{Widget, WidgetError, check};
use crate::v3::domain::definition::{DefinitionId, DefinitionKind};
use crate::v3::domain::kinds::KindError;
use crate::v3::domain::query::metric::Metric;
use crate::v3::domain::query::metric_query::ColumnKind;
use crate::v3::store::datasets::memory::MemoryDatasets;
use crate::v3::store::definitions::memory::MemoryDefinitions;

const CLOCKED: bool = true;
const CHARTS: [&str; 3] = ["line", "bar", "area"];

fn parsed(body: serde_json::Value) -> Metric {
    Metric::parse(body).unwrap_or_else(|error| panic!("the fixture parses: {error}"))
}

fn widget(body: serde_json::Value) -> Widget {
    serde_json::from_value(body).unwrap_or_else(|error| panic!("the fixture parses: {error}"))
}

fn activity() -> Metric {
    parsed(json!({
        "dataset": "events",
        "fields": [
            { "agg": "count", "type": "int", "as_name": "commits" },
            { "field": "reviews", "type": "int", "agg": "sum", "as_name": "reviews" },
            { "field": "comments", "type": "int", "agg": "sum", "as_name": "comments" },
            { "field": "author", "type": "string", "agg": "max", "as_name": "last_author" }
        ],
        "filters": []
    }))
}

fn grouped_activity() -> Metric {
    parsed(json!({
        "dataset": "events",
        "fields": [
            { "field": "team", "type": "string", "as_name": "team" },
            { "agg": "count", "type": "int", "as_name": "commits" }
        ],
        "group_by": ["bucket", "team"],
        "filters": []
    }))
}

fn kinds_of(metric: &Metric) -> Vec<(String, ColumnKind)> {
    let Metric::Query(query) = metric else {
        panic!("the fixture is a query");
    };
    query.column_kinds(None, CLOCKED)
}

fn columns(count: usize) -> Vec<String> {
    (0..count).map(|column| format!("value_{column}")).collect()
}

#[test]
fn a_chart_draws_each_column_of_a_list_of_y_columns_its_metric_produces() {
    for kind in CHARTS {
        let drawn = widget(json!({
            "type": kind, "metric": "activity", "x": "bucket", "y": ["commits", "reviews"]
        }));
        assert!(
            drawn.check_against(&activity(), CLOCKED).is_ok(),
            "{kind} draws two columns of its metric"
        );
        assert!(
            drawn.check_kinds(&kinds_of(&activity())).is_ok(),
            "{kind} draws two number columns"
        );

        let unknown = widget(json!({
            "type": kind, "metric": "activity", "x": "bucket", "y": ["commits", "merges"]
        }));
        assert!(
            matches!(
                unknown.check_against(&activity(), CLOCKED),
                Err(WidgetError::UnknownColumn { ref column, .. }) if column == "merges"
            ),
            "{kind} refuses a column of the list that its metric has not got"
        );
    }
}

#[test]
fn a_list_of_y_columns_holds_two_to_eight_columns() {
    for count in [2, 8] {
        let drawn = widget(json!({
            "type": "line", "metric": "m", "x": "bucket", "y": columns(count)
        }));
        assert!(drawn.check_shape().is_ok(), "should accept {count} columns");
    }

    for count in [0, 1, 9] {
        let drawn = widget(json!({
            "type": "line", "metric": "m", "x": "bucket", "y": columns(count)
        }));
        assert!(
            matches!(drawn.check_shape(), Err(WidgetError::ValueCount(named)) if named == count),
            "should refuse {count} columns"
        );
    }
}

#[test]
fn a_list_of_y_columns_names_each_column_once() {
    let drawn = widget(json!({
        "type": "bar", "metric": "m", "x": "bucket", "y": ["commits", "reviews", "commits"]
    }));

    assert!(matches!(
        drawn.check_shape(),
        Err(WidgetError::RepeatedValue(ref column)) if column == "commits"
    ));
}

#[test]
fn a_list_of_y_columns_and_a_series_are_not_in_one_chart() {
    for kind in CHARTS {
        let drawn = widget(json!({
            "type": kind, "metric": "m", "x": "bucket", "y": ["commits", "reviews"],
            "series": "team"
        }));

        assert!(
            matches!(drawn.check_shape(), Err(WidgetError::ValuesWithSeries)),
            "{kind} refuses a list of y columns split by a series"
        );
    }
}

#[test]
fn each_column_of_a_list_of_y_columns_is_a_number() {
    let drawn = widget(json!({
        "type": "line", "metric": "activity", "x": "bucket", "y": ["commits", "last_author"]
    }));
    let by_bucket = widget(json!({
        "type": "line", "metric": "activity", "x": "bucket", "y": ["bucket", "commits"]
    }));

    assert!(matches!(
        drawn.check_kinds(&kinds_of(&activity())),
        Err(WidgetError::NotANumber { ref column, ref metric })
            if column == "last_author" && metric == "activity"
    ));
    assert!(matches!(
        by_bucket.check_kinds(&kinds_of(&activity())),
        Err(WidgetError::NotANumber { ref column, .. }) if column == "bucket"
    ));
}

#[test]
fn one_y_column_keeps_the_kinds_it_had() {
    let drawn = widget(json!({
        "type": "bar", "metric": "activity", "x": "bucket", "y": "last_author"
    }));

    assert!(drawn.check_kinds(&kinds_of(&activity())).is_ok());
}

#[test]
fn a_chart_compares_one_y_column_by_the_bucket_over_a_metric_with_one_row_per_period() {
    for kind in CHARTS {
        let drawn = widget(json!({
            "type": kind, "metric": "activity", "x": "bucket", "y": "commits", "compare": true
        }));

        assert!(
            drawn.check_against(&activity(), CLOCKED).is_ok(),
            "{kind} compares one column by the bucket"
        );
    }
}

#[test]
fn a_chart_compares_only_by_the_bucket() {
    let drawn = widget(json!({
        "type": "bar", "metric": "activity", "x": "last_author", "y": "commits",
        "compare": true
    }));

    assert!(matches!(
        drawn.check_against(&activity(), CLOCKED),
        Err(WidgetError::CompareNotByBucket(ref column)) if column == "last_author"
    ));
}

#[test]
fn a_compared_chart_draws_one_y_column_and_no_series() {
    let refused = [
        json!({ "type": "line", "metric": "activity", "x": "bucket", "y": ["commits", "reviews"],
                "compare": true }),
        json!({ "type": "area", "metric": "activity", "x": "bucket", "y": "commits",
                "series": "last_author", "compare": true }),
    ];

    for body in refused {
        assert!(
            matches!(
                widget(body.clone()).check_against(&activity(), CLOCKED),
                Err(WidgetError::CompareSplit)
            ),
            "should refuse: {body}"
        );
    }
}

#[test]
fn a_chart_compares_only_a_metric_with_one_row_per_period() {
    let compared = widget(json!({
        "type": "line", "metric": "commits_per_team", "x": "bucket", "y": "commits",
        "compare": true
    }));
    let plain = widget(json!({
        "type": "line", "metric": "commits_per_team", "x": "bucket", "y": "commits"
    }));

    assert!(matches!(
        compared.check_against(&grouped_activity(), CLOCKED),
        Err(WidgetError::CompareOfManyRows(ref named)) if named == "commits_per_team"
    ));
    assert!(plain.check_against(&grouped_activity(), CLOCKED).is_ok());
}

#[test]
fn a_chart_compares_a_metric_grouped_by_the_bucket_alone() {
    let by_bucket = parsed(json!({
        "dataset": "events",
        "fields": [{ "agg": "count", "type": "int", "as_name": "commits" }],
        "group_by": ["bucket"],
        "filters": []
    }));
    let compared = widget(json!({
        "type": "line", "metric": "commits_per_bucket", "x": "bucket", "y": "commits",
        "compare": true
    }));

    assert!(compared.check_against(&by_bucket, CLOCKED).is_ok());
}

#[test]
fn the_legend_of_a_chart_names_each_series_once() {
    let labelled = |labels: serde_json::Value| {
        parsed(json!({
            "dataset": "events",
            "fields": [
                { "agg": "count", "type": "int", "as_name": "commits", "label": labels["commits"] },
                { "field": "reviews", "type": "int", "agg": "sum", "as_name": "reviews",
                  "label": labels["reviews"] },
                { "field": "lines", "type": "int", "agg": "sum", "as_name": "Commits" }
            ],
            "filters": []
        }))
    };
    let unlabelled = json!({ "commits": null, "reviews": null });
    let cases = [
        (
            json!(["commits", "reviews"]),
            false,
            unlabelled.clone(),
            None,
        ),
        (
            json!(["commits", "Commits"]),
            false,
            unlabelled.clone(),
            Some("Commits"),
        ),
        (
            json!(["commits", "reviews"]),
            false,
            json!({ "commits": null, "reviews": "Commits" }),
            Some("Commits"),
        ),
        (
            json!(["commits", "reviews"]),
            false,
            json!({ "commits": "Done", "reviews": "Done" }),
            Some("Done"),
        ),
        (json!("commits"), true, unlabelled, None),
        (
            json!("commits"),
            true,
            json!({ "commits": "Previous period", "reviews": null }),
            Some("Previous period"),
        ),
        (
            json!("commits"),
            false,
            json!({ "commits": "Previous period", "reviews": null }),
            None,
        ),
    ];

    for (y, compare, labels, repeated) in cases {
        let drawn = widget(json!({
            "type": "line", "metric": "activity", "x": "bucket", "y": y, "compare": compare
        }));

        let checked = drawn.check_against(&labelled(labels.clone()), CLOCKED);

        match repeated {
            None => assert!(
                checked.is_ok(),
                "should accept {y} with {labels}: {checked:?}"
            ),
            Some(name) => assert!(
                matches!(checked, Err(WidgetError::RepeatedSeriesName(ref named)) if named == name),
                "should refuse {y} with {labels}: {checked:?}"
            ),
        }
    }
}

#[test]
fn compare_on_a_chart_is_a_flag_only() {
    for (compare, accepted) in [
        (json!(true), true),
        (json!(false), true),
        (json!({}), false),
        (json!({ "better": "higher" }), false),
        (json!("previous"), false),
    ] {
        let parsed: Result<Widget, _> = serde_json::from_value(json!({
            "type": "line", "metric": "m", "x": "bucket", "y": "runs", "compare": compare
        }));

        assert_eq!(parsed.is_ok(), accepted, "compare {compare}");
    }
}

#[test]
fn a_y_column_is_text_or_a_list_of_text() {
    for y in [
        json!(5),
        json!([1, 2]),
        json!({ "column": "runs" }),
        json!(null),
    ] {
        let parsed: Result<Widget, _> = serde_json::from_value(json!({
            "type": "bar", "metric": "m", "x": "bucket", "y": y
        }));

        assert!(parsed.is_err(), "should refuse y {y}");
    }
}

#[tokio::test]
async fn a_widget_is_put_only_when_each_column_of_its_list_of_y_columns_is_a_number() {
    let store = MemoryDefinitions::new();
    let metric =
        DefinitionId::parse("activity").unwrap_or_else(|error| panic!("the name parses: {error}"));
    store
        .seed(
            DefinitionKind::Metric,
            &metric,
            &json!({
                "table": "events",
                "fields": [
                    { "column": "id", "type": "int", "agg": "count", "as_name": "commits" },
                    { "column": "reviews", "type": "int", "agg": "sum", "as_name": "reviews" },
                    { "column": "author", "type": "string", "agg": "max", "as_name": "last_author" }
                ]
            }),
        )
        .await
        .unwrap_or_else(|error| panic!("the store accepts it: {error}"));
    let datasets = MemoryDatasets::at(chrono::Utc::now());
    let put = |y: serde_json::Value| json!({ "type": "bar", "metric": "activity", "x": "last_author", "y": y });

    let numbers = check(&put(json!(["commits", "reviews"])), &store, &datasets).await;
    let text = check(&put(json!(["commits", "last_author"])), &store, &datasets).await;

    assert!(numbers.is_ok(), "got {numbers:?}");
    assert!(
        matches!(
            text,
            Err(KindError::Widget(WidgetError::NotANumber { ref column, .. }))
                if column == "last_author"
        ),
        "got {text:?}"
    );
}
