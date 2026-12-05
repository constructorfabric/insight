use axum::http::StatusCode;
use serde_json::json;

use super::{Harness, field_of, narrowed};

#[tokio::test]
async fn a_point_narrows_the_rows_by_the_columns_its_widget_maps_each_role_to() {
    let harness = Harness::new(true).await;
    let cases = [
        (
            "a bar by its x",
            "by-team",
            json!({ "x": "core" }),
            ") AS __m WHERE toString(__m.`team`) = 'core'",
        ),
        (
            "a stacked segment by its x and its series",
            "stacked",
            json!({ "x": "core", "series": "pass" }),
            ") AS __m WHERE toString(__m.`team`) = 'core' AND toString(__m.`outcome`) = 'pass'",
        ),
        (
            "a bar for rows that hold no x",
            "by-team",
            json!({ "x": null }),
            ") AS __m WHERE isNull(__m.`team`)",
        ),
        (
            "a bar over a whole number",
            "by-lines",
            json!({ "x": 4 }),
            ") AS __m WHERE toInt64OrNull(toString(__m.`lines`)) = 4",
        ),
        (
            "a whole-number field that the warehouse answers with a fraction",
            "by-lines",
            json!({ "x": 2.5 }),
            ") AS __m WHERE toFloat64OrNull(toString(__m.`lines`)) = 2.5",
        ),
        (
            "a text field that the warehouse answers with a number",
            "by-team",
            json!({ "x": 42 }),
            ") AS __m WHERE toString(__m.`team`) = '42'",
        ),
    ];

    for (case, widget, point, expected) in cases {
        let (status, body) = harness.drill(widget, &json!({ "point": point })).await;

        assert_eq!(status, StatusCode::OK, "{case}: {body}");
        assert_eq!(body["selection"]["point"], point, "{case}: {body}");
        assert_eq!(narrowed(&harness.last_read()), expected, "{case}");
    }
}

#[tokio::test]
async fn a_read_without_a_point_is_not_narrowed_and_names_no_point() {
    let harness = Harness::new(true).await;

    let (status, body) = harness.drill("stacked", &json!({})).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["selection"].get("point").is_none(), "{body}");
    assert_eq!(narrowed(&harness.last_read()), ") AS __m");
}

#[tokio::test]
async fn a_role_the_detail_metric_does_not_carry_is_dropped_and_left_out_of_the_answer() {
    let harness = Harness::new(true).await;

    let (status, body) = harness
        .drill(
            "detailed",
            &json!({ "point": { "x": "core", "series": "pass" } }),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["selection"]["point"], json!({ "x": "core" }), "{body}");
    assert_eq!(
        narrowed(&harness.last_read()),
        ") AS __m WHERE toString(__m.`team`) = 'core'"
    );
}

#[tokio::test]
async fn a_point_that_cannot_be_read_is_refused_by_its_role_before_any_read() {
    let harness = Harness::new(true).await;
    let cases = [
        (
            "text for a whole number",
            "by-lines",
            json!({ "point": { "x": "many" } }),
            "point.x",
        ),
        (
            "an object for text",
            "by-team",
            json!({ "point": { "x": { "column": "author", "value": "core" } } }),
            "point.x",
        ),
        (
            "a role the widget does not map",
            "by-team",
            json!({ "point": { "series": "pass" } }),
            "point.series",
        ),
        (
            "a column name in place of a role",
            "by-team",
            json!({ "point": { "author": "core" } }),
            "body",
        ),
        (
            "a bucket that is not a date",
            "daily",
            json!({ "range": "2026-09-01/2026-09-15", "bucket": true, "point": { "x": "soon" } }),
            "point.x",
        ),
        (
            "a bucket that starts no week",
            "daily",
            json!({ "range": "2026-09-02/2026-11-01", "bucket": true, "point": { "x": "2026-09-03" } }),
            "point.x",
        ),
        (
            "a bucket past the board range",
            "daily",
            json!({ "range": "2026-09-02/2026-11-01", "bucket": true, "point": { "x": "2026-11-02" } }),
            "point.x",
        ),
    ];

    for (case, widget, asked, field) in cases {
        let (status, body) = harness.drill(widget, &asked).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{case}: {body}");
        assert_eq!(field_of(&body), field, "{case}: {body}");
    }
    let reads = harness.reads();
    assert!(
        reads.iter().all(|sql| !sql.contains("__drilldown_flag")),
        "a refused point reads no rows: {reads:?}"
    );
}

#[tokio::test]
async fn a_point_does_not_change_who_may_read_the_rows_behind_a_widget() {
    for administrator in [true, false] {
        let harness = Harness::new(administrator).await;

        let (plain, _) = harness.drill("by-team", &json!({})).await;
        let (pointed, body) = harness
            .drill("by-team", &json!({ "point": { "x": "core" } }))
            .await;

        assert_eq!(pointed, plain, "administrator {administrator}: {body}");
    }
}
