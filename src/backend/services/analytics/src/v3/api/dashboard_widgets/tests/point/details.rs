use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{BOARD, Harness, narrowed};
use crate::v3::api::metric_drilldown::tests::linked_to_the_example_host;
use crate::v3::domain::definition::DefinitionKind;
use crate::v3::domain::query::metric_query::carried_column;

const WIDGET: &str = "by-team-detailed";

fn commits_with(outcome: &str, fields: &Value) -> Value {
    json!({
        "dataset": "commits",
        "fields": fields,
        "filters": [{ "field": "outcome", "type": "string", "op": "eq", "value": outcome }]
    })
}

fn listed_fields() -> Value {
    json!([
        { "field": "team", "type": "string", "as_name": "team" },
        { "field": "outcome", "type": "string", "as_name": "outcome" },
        { "field": "lines", "type": "int", "as_name": "lines" }
    ])
}

impl Harness {
    async fn board_drawing_only(&self, widget: &Value) {
        self.stored(DefinitionKind::Widget, WIDGET, widget).await;
        self.stored(
            DefinitionKind::Dashboard,
            BOARD,
            &json!({ "title": "Board", "items": [{ "widget": WIDGET }] }),
        )
        .await;
    }

    async fn detailed_by(&self, failed_fields: &Value) {
        self.stored(
            DefinitionKind::Metric,
            "passed-commits",
            &commits_with("pass", &listed_fields()),
        )
        .await;
        self.stored(
            DefinitionKind::Metric,
            "failed-commits",
            &commits_with("fail", failed_fields),
        )
        .await;
        self.board_drawing_only(&json!({
            "type": "bar", "metric": "per-team", "x": "team", "y": "total",
            "detail": ["passed-commits", "failed-commits"]
        }))
        .await;
    }
}

#[tokio::test]
async fn a_point_lists_the_rows_of_every_detail_metric_narrowed_to_it_in_one_read() {
    let harness = Harness::new(true).await;
    harness.detailed_by(&listed_fields()).await;

    let (status, body) = harness
        .drill(WIDGET, &json!({ "point": { "x": "core" } }))
        .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["selection"]["metric"], "passed-commits", "{body}");
    assert_eq!(body["selection"]["point"], json!({ "x": "core" }), "{body}");
    let sql = harness.last_read();
    let union = &sql[..sql.rfind(") AS __m").unwrap_or_default()];
    let parts: Vec<&str> = union.split(" UNION ALL ").collect();
    assert_eq!(parts.len(), 2, "one read lists both detail metrics: {sql}");
    assert!(
        parts[0].contains("'pass'") && !parts[0].contains("'fail'"),
        "the first part reads the first detail metric: {sql}"
    );
    assert!(
        parts[1].contains("'fail'") && !parts[1].contains("'pass'"),
        "the second part reads the second detail metric: {sql}"
    );
    for part in &parts {
        assert!(
            part.contains(
                "SELECT toString(`team`) AS `team`, toString(`outcome`) AS `outcome`, \
                 toString(`lines`) AS `lines` FROM ("
            ),
            "each part answers the shown columns alone, as text: {sql}"
        );
    }
    assert_eq!(
        narrowed(&sql),
        ") AS __m WHERE toString(__m.`team`) = 'core'",
        "the point narrows the rows of both metrics"
    );
}

#[tokio::test]
async fn detail_metrics_that_no_longer_answer_the_same_columns_are_refused_before_any_read() {
    let lines = |settings: Value| {
        let mut field = json!({ "field": "lines", "type": "int", "as_name": "lines" });
        if let (Some(field), Some(settings)) = (field.as_object_mut(), settings.as_object()) {
            field.extend(settings.clone());
        }
        field
    };
    let retyped = json!({ "field": "occurred_at", "type": "string", "as_name": "lines" });
    let cases = [
        ("retyped", retyped),
        ("in hours", lines(json!({ "unit": "h" }))),
        ("a percent", lines(json!({ "percent": true }))),
        ("exact", lines(json!({ "exact": true }))),
    ];

    for (case, last) in cases {
        let harness = Harness::new(true).await;
        let fields = json!([
            { "field": "team", "type": "string", "as_name": "team" },
            { "field": "outcome", "type": "string", "as_name": "outcome" },
            last
        ]);
        harness.detailed_by(&fields).await;

        let (status, body) = harness
            .drill(WIDGET, &json!({ "point": { "x": "core" } }))
            .await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{case}: {body}");
        assert_eq!(
            body["context"]["violations"][0]["type"], "DETAILS_DIFFER",
            "{case}: {body}"
        );
        let reads = harness.reads();
        assert!(
            reads.iter().all(|sql| !sql.contains("__drilldown_flag")),
            "{case}: a refused drilldown reads no rows: {reads:?}"
        );
    }
}

fn pull_requests_in(table: &str, state: &str) -> Value {
    json!({
        "table": table,
        "fields": [
            { "column": "title", "type": "string", "as_name": "title" },
            { "column": "pr_number", "type": "int", "as_name": "number" }
        ],
        "filters": [{ "column": "state", "type": "string", "op": "eq", "value": state }]
    })
}

#[tokio::test]
async fn detail_metrics_carry_the_keys_of_a_record_table_only_when_they_all_read_it() {
    let cases = [
        ("silver.class_git_pull_requests", true),
        ("example.pull_requests", false),
    ];

    for (second_table, carried) in cases {
        let harness = Harness::linked(true, linked_to_the_example_host()).await;
        harness
            .stored(
                DefinitionKind::Metric,
                "open-pull-requests",
                &pull_requests_in("silver.class_git_pull_requests", "OPEN"),
            )
            .await;
        harness
            .stored(
                DefinitionKind::Metric,
                "merged-pull-requests",
                &pull_requests_in(second_table, "MERGED"),
            )
            .await;
        harness
            .board_drawing_only(&json!({
                "type": "table", "metric": "per-team", "columns": ["team"],
                "detail": ["open-pull-requests", "merged-pull-requests"]
            }))
            .await;

        let (status, body) = harness.drill(WIDGET, &json!({})).await;

        assert_eq!(status, StatusCode::OK, "{second_table}: {body}");
        let sql = harness.last_read();
        let carrying_parts = sql
            .matches(&format!("AS `{}`", carried_column("pr_number")))
            .count();
        assert_eq!(
            carrying_parts,
            if carried { 2 } else { 0 },
            "{second_table}: every part carries the keys or none does: {sql}"
        );
    }
}
