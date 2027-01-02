use axum::http::StatusCode;
use serde_json::json;

use super::{Harness, field_of, millis, narrowed};

#[tokio::test]
async fn a_bucket_point_reads_one_bucket_of_the_board_range_and_no_more() {
    let harness = Harness::new(true).await;
    let cases = [
        (
            "a day of a two-week range",
            "2026-09-01/2026-09-15",
            "2026-09-03 00:00:00",
            millis(2026, 9, 3),
            millis(2026, 9, 4),
        ),
        (
            "a week that starts before the range",
            "2026-09-02/2026-11-01",
            "2026-08-31",
            millis(2026, 9, 2),
            millis(2026, 9, 7),
        ),
        (
            "a week that ends after the range",
            "2026-09-02/2026-11-01",
            "2026-10-26",
            millis(2026, 10, 26),
            millis(2026, 11, 1),
        ),
        (
            "a month of all time",
            "inf",
            "2026-09-01",
            millis(2026, 9, 1),
            millis(2026, 10, 1),
        ),
    ];

    for (case, range, bucket, from, to) in cases {
        let asked = json!({ "range": range, "bucket": true, "point": { "x": bucket } });

        let (status, body) = harness.drill("daily", &asked).await;

        assert_eq!(status, StatusCode::OK, "{case}: {body}");
        assert_eq!(body["selection"]["point"], json!({ "x": bucket }), "{case}");
        let sql = harness.last_read();
        assert!(
            sql.contains(&format!(">= fromUnixTimestamp64Milli({from}, 'UTC')")),
            "{case}: {sql}"
        );
        assert!(
            sql.contains(&format!("< fromUnixTimestamp64Milli({to}, 'UTC')")),
            "{case}: {sql}"
        );
    }
}

#[tokio::test]
async fn a_bucket_point_of_a_metric_that_pins_its_grain_reads_one_bucket_of_that_grain() {
    let harness = Harness::new(true).await;

    for widget in ["monthly", "monthly-detailed"] {
        let asked = json!({
            "range": "2026-09-02/2026-12-01", "bucket": true, "point": { "x": "2026-10-01" }
        });

        let (status, body) = harness.drill(widget, &asked).await;

        assert_eq!(status, StatusCode::OK, "{widget}: {body}");
        let sql = harness.last_read();
        assert!(
            sql.contains(&format!(
                ">= fromUnixTimestamp64Milli({}, 'UTC')",
                millis(2026, 10, 1)
            )) && sql.contains(&format!(
                "< fromUnixTimestamp64Milli({}, 'UTC')",
                millis(2026, 11, 1)
            )),
            "{widget}: a 90-day range charts by week, and the metric pins a month: {sql}"
        );
    }
}

#[tokio::test]
async fn a_day_point_reads_its_day_through_a_detail_that_pins_a_month() {
    let harness = Harness::new(true).await;
    let asked = json!({
        "range": "2026-09-01/2026-09-15", "bucket": true, "point": { "x": "2026-09-03 00:00:00" }
    });

    let (status, body) = harness.drill("daily-detailed-monthly", &asked).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    let sql = harness.last_read();
    assert!(
        sql.contains(&format!(
            ">= fromUnixTimestamp64Milli({}, 'UTC')",
            millis(2026, 9, 3)
        )) && sql.contains(&format!(
            "< fromUnixTimestamp64Milli({}, 'UTC')",
            millis(2026, 9, 4)
        )),
        "the detail reads the day of the point, which its month holds only in part: {sql}"
    );
}

#[tokio::test]
async fn the_next_page_keeps_the_point_and_its_cursor_refuses_a_wider_read() {
    let harness = Harness::new(true).await;
    let point = json!({ "x": "core", "series": "pass" });
    let (status, first) = harness
        .drill("stacked", &json!({ "limit": 1, "point": point }))
        .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let cursor = first["next_cursor"].clone();
    assert!(cursor.is_string(), "{first}");

    let (status, second) = harness
        .drill(
            "stacked",
            &json!({ "limit": 1, "point": point, "cursor": cursor }),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["selection"]["point"], point, "{second}");
    let sql = harness.last_read();
    assert!(
        narrowed(&sql).starts_with(
            ") AS __m WHERE toString(__m.`team`) = 'core' AND toString(__m.`outcome`) = 'pass' AND tuple("
        ),
        "{sql}"
    );

    for wider in [
        json!({ "limit": 1, "cursor": cursor }),
        json!({ "limit": 1, "cursor": cursor, "point": { "x": "core" } }),
    ] {
        let (status, body) = harness.drill("stacked", &wider).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{wider}: {body}");
        assert_eq!(field_of(&body), "cursor", "{wider}: {body}");
    }
}

#[tokio::test]
async fn a_bucket_point_is_capped_by_the_window_it_reads_on_every_page() {
    let harness = Harness::new(true).await;
    let range = "2026-01-01/2026-07-01";

    let (status, body) = harness
        .drill("capped-daily", &json!({ "range": range, "bucket": true }))
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the whole range is past the cap: {body}"
    );

    let asked =
        json!({ "range": range, "bucket": true, "limit": 1, "point": { "x": "2026-03-01" } });
    let (status, first) = harness.drill("capped-daily", &asked).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let cursor = first["next_cursor"].clone();
    assert!(cursor.is_string(), "{first}");

    let mut next = asked.clone();
    next["cursor"] = cursor;
    let (status, second) = harness.drill("capped-daily", &next).await;
    assert_eq!(status, StatusCode::OK, "{second}");
}

#[tokio::test]
async fn a_field_named_bucket_narrows_by_equality_when_the_read_has_no_grain() {
    let harness = Harness::new(true).await;

    let (status, body) = harness
        .drill("by-size", &json!({ "point": { "x": "small" } }))
        .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["selection"]["point"],
        json!({ "x": "small" }),
        "{body}"
    );
    assert_eq!(
        narrowed(&harness.last_read()),
        ") AS __m WHERE toString(__m.`bucket`) = 'small'"
    );
}
