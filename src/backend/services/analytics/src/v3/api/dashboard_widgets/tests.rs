use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use clickhouse::test::Mock;
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::register_routes;
use crate::v3::api::AppState;
use crate::v3::chat::ChatClient;
use crate::v3::domain::definition::{DefinitionId, DefinitionKind};
use crate::v3::domain::query::metric_query::{People, Warehouse};
use crate::v3::store::definitions::memory::MemoryDefinitions;
use crate::v3::store::identity::IdentityClient;

mod point;
mod trends;

type R = Result<(), Box<dyn std::error::Error>>;

const BOARD: &str = "board";

struct Harness {
    _clickhouse: Mock,
    router: Router,
    definitions: Arc<MemoryDefinitions>,
}

impl Harness {
    fn new() -> Self {
        let mut mock = Mock::new();
        mock.non_exhaustive();
        let url = mock.url();
        let definitions = Arc::new(MemoryDefinitions::new());
        let commits = json!({
            "title": "Commits",
            "fields": [
                { "name": "occurred_at", "path": "occurred_at", "type": "datetime" },
                { "name": "lines", "path": "lines", "type": "int" }
            ]
        });
        let state = Arc::new(AppState::new(
            Warehouse::for_tests(
                insight_clickhouse::Client::new(insight_clickhouse::Config::new(url, "insight")),
                People::new("identity"),
            ),
            definitions.clone(),
            ChatClient::keyless(),
            IdentityClient::fixed(true),
            crate::v3::api::Datasets::holding(url, &[("commits", commits)]),
            crate::v3::store::catalog::Catalog::fixed(Vec::new()),
        ));
        let openapi = toolkit::api::OpenApiRegistryImpl::new();

        Self {
            _clickhouse: mock,
            router: register_routes(Router::new(), &openapi, &state),
            definitions,
        }
    }

    async fn stored(&self, kind: DefinitionKind, id: &str, body: &Value) -> R {
        self.definitions
            .seed(kind, &DefinitionId::parse(id)?, body)
            .await?;

        Ok(())
    }

    async fn listed(&self) -> Result<(StatusCode, Value), Box<dyn std::error::Error>> {
        let request = Request::builder()
            .header("authorization", "Bearer synthetic-token")
            .uri(format!("/v1/dashboards/{BOARD}/widgets"))
            .body(Body::empty())?;
        let response = self.router.clone().oneshot(request).await?;
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 64 * 1024).await?;

        Ok((status, serde_json::from_slice(&bytes)?))
    }
}

fn per_team(table: &str, measure: &Value) -> Value {
    json!({
        "table": table,
        "fields": [{ "column": "team", "type": "string", "as_name": "team" }, measure],
        "group_by": ["team"]
    })
}

#[derive(Debug, Default)]
struct Case {
    widget: &'static str,
    metric: Value,
    percents: Option<Value>,
    units: Option<Value>,
    labels: Option<Value>,
    currencies: Option<Value>,
    grain: Option<Value>,
    groups: Option<Value>,
}

fn cases() -> [Case; 6] {
    [
        Case {
            widget: "over-a-dataset",
            metric: json!({
                "dataset": "commits",
                "fields": [
                    { "agg": "count", "type": "int", "as_name": "total" },
                    { "field": "lines", "type": "int", "agg": "sum", "as_name": "review", "unit": "h", "label": "Review time" },
                    { "divide": ["review", "total"], "type": "float", "as_name": "share", "percent": true }
                ]
            }),
            percents: Some(json!(["share"])),
            units: Some(json!({ "review": "h" })),
            labels: Some(json!({ "review": "Review time" })),
            currencies: None,
            grain: None,
            groups: None,
        },
        Case {
            widget: "over-a-table",
            metric: json!({
                "database": "silver",
                "table": "class_git_ci_runs",
                "time": { "column": "created_at" },
                "fields": [
                    { "column": "pipeline_name", "type": "string", "as_name": "pipeline_name" },
                    { "column": "run_id", "type": "int", "agg": "count", "as_name": "runs" },
                    {
                        "column": "run_id", "type": "int", "agg": "count", "as_name": "failed",
                        "when": [{ "column": "outcome", "type": "string", "op": "eq", "value": "failure" }]
                    },
                    { "divide": ["failed", "runs"], "type": "float", "as_name": "failure_share", "percent": true },
                    { "column": "duration_s", "type": "int", "agg": "avg", "as_name": "wait", "unit": "s" },
                    { "column": "cost_cents", "type": "int", "agg": "sum", "as_name": "spend", "money": { "currency": "USD", "cents": true } }
                ],
                "group_by": ["pipeline_name"],
                "order_by": { "field": "pipeline_name" },
                "grain": "month"
            }),
            percents: Some(json!(["failure_share"])),
            units: Some(json!({ "wait": "s" })),
            labels: None,
            currencies: Some(json!({ "spend": "USD" })),
            grain: Some(json!("month")),
            groups: Some(json!(["pipeline_name"])),
        },
        Case {
            widget: "combined",
            metric: json!({
                "combine": { "incidents": "incident-minutes", "deploys": "deploy-counts" },
                "group_by": ["team"],
                "fields": [
                    { "as_name": "minutes", "field": "incidents.minutes" },
                    { "as_name": "deploys", "field": "deploys.count" },
                    { "as_name": "rate", "divide": ["minutes", "deploys"], "percent": true, "label": "Minutes per deploy" }
                ]
            }),
            percents: Some(json!(["rate"])),
            units: Some(json!({ "minutes": "min" })),
            labels: Some(json!({ "rate": "Minutes per deploy" })),
            currencies: None,
            grain: None,
            groups: Some(json!(["team"])),
        },
        Case {
            widget: "plain-count",
            metric: json!({
                "dataset": "commits",
                "fields": [{ "agg": "count", "type": "int", "as_name": "total" }]
            }),
            ..Case::default()
        },
        Case {
            widget: "not-compilable",
            metric: json!({
                "dataset": "never_declared",
                "fields": [{ "field": "lines", "type": "int", "agg": "sum", "as_name": "review", "unit": "h" }]
            }),
            ..Case::default()
        },
        Case {
            widget: "per-bucket-and-team",
            metric: json!({
                "dataset": "commits",
                "fields": [{ "field": "day", "type": "string", "as_name": "team" }, { "agg": "count", "type": "int", "as_name": "total" }],
                "group_by": ["bucket", "team"]
            }),
            percents: None,
            units: None,
            labels: None,
            currencies: None,
            grain: None,
            groups: Some(json!(["team"])),
        },
    ]
}

impl Harness {
    async fn board_of(&self, cases: &[Case]) -> R {
        let incidents = per_team(
            "incidents",
            &json!({ "column": "minutes", "type": "int", "agg": "sum", "as_name": "minutes", "unit": "min", "label": "Incident minutes" }),
        );
        let deploys = per_team(
            "deploys",
            &json!({ "agg": "count", "type": "int", "as_name": "count" }),
        );
        self.stored(DefinitionKind::Metric, "incident-minutes", &incidents)
            .await?;
        self.stored(DefinitionKind::Metric, "deploy-counts", &deploys)
            .await?;

        for case in cases {
            let widget = json!({ "type": "table", "metric": case.widget, "columns": [] });
            self.stored(DefinitionKind::Metric, case.widget, &case.metric)
                .await?;
            self.stored(DefinitionKind::Widget, case.widget, &widget)
                .await?;
        }
        let items: Vec<Value> = cases
            .iter()
            .map(|case| json!({ "widget": case.widget }))
            .collect();

        self.stored(
            DefinitionKind::Dashboard,
            BOARD,
            &json!({ "title": "Board", "items": items }),
        )
        .await
    }
}

#[tokio::test]
async fn each_listed_widget_names_the_percent_duration_labelled_currency_and_group_columns_of_its_metric()
-> R {
    let harness = Harness::new();
    let cases = cases();
    harness.board_of(&cases).await?;

    let (status, listed) = harness.listed().await?;

    assert_eq!(status, StatusCode::OK, "{listed}");
    let widgets = listed["items"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        widgets.len(),
        cases.len(),
        "every widget is listed: {listed}"
    );
    for (case, widget) in cases.iter().zip(&widgets) {
        let id = case.widget;
        assert_eq!(widget["id"], json!(id), "{listed}");
        assert_eq!(
            widget.get("percents"),
            case.percents.as_ref(),
            "{id}: {widget}"
        );
        assert_eq!(widget.get("units"), case.units.as_ref(), "{id}: {widget}");
        assert_eq!(widget.get("labels"), case.labels.as_ref(), "{id}: {widget}");
        assert_eq!(
            widget.get("currencies"),
            case.currencies.as_ref(),
            "{id}: {widget}"
        );
        assert_eq!(widget.get("grain"), case.grain.as_ref(), "{id}: {widget}");
        assert_eq!(widget.get("groups"), case.groups.as_ref(), "{id}: {widget}");
    }

    Ok(())
}

#[tokio::test]
async fn each_listed_widget_says_whether_the_detail_metric_its_drilldown_reads_takes_a_window() -> R
{
    let harness = Harness::new();
    let run_ids = json!([{ "column": "run_id", "type": "int", "as_name": "run_id" }]);
    harness
        .stored(
            DefinitionKind::Metric,
            "clocked",
            &json!({ "table": "runs", "time": { "column": "created_at" }, "fields": run_ids }),
        )
        .await?;
    harness
        .stored(
            DefinitionKind::Metric,
            "clocked-too",
            &json!({ "table": "jobs", "time": { "column": "created_at" }, "fields": run_ids }),
        )
        .await?;
    harness
        .stored(
            DefinitionKind::Metric,
            "clockless",
            &json!({ "table": "runs", "fields": run_ids }),
        )
        .await?;
    let cases = [
        ("clocked-detail", json!("clocked"), true),
        ("clockless-detail", json!("clockless"), false),
        ("clocked-details", json!(["clocked", "clocked-too"]), true),
        (
            "one-clockless-detail",
            json!(["clocked", "clockless"]),
            false,
        ),
        ("no-detail", Value::Null, false),
    ];
    for (widget, detail, _) in &cases {
        let mut body = json!({ "type": "table", "metric": "clocked", "columns": [] });
        if !detail.is_null() {
            body["detail"] = detail.clone();
        }
        harness
            .stored(DefinitionKind::Widget, widget, &body)
            .await?;
    }
    let items: Vec<Value> = cases
        .iter()
        .map(|(widget, ..)| json!({ "widget": widget }))
        .collect();
    harness
        .stored(
            DefinitionKind::Dashboard,
            BOARD,
            &json!({ "title": "Board", "items": items }),
        )
        .await?;

    let (status, listed) = harness.listed().await?;

    assert_eq!(status, StatusCode::OK, "{listed}");
    let widgets = listed["items"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        widgets.len(),
        cases.len(),
        "every widget is listed: {listed}"
    );
    for ((widget, _, windowed), drawn) in cases.iter().zip(&widgets) {
        assert_eq!(drawn["id"], json!(widget), "{drawn}");
        assert_eq!(
            drawn["detail_windowed"],
            json!(windowed),
            "{widget}: {drawn}"
        );
    }

    Ok(())
}

impl Harness {
    async fn ranked_metrics(&self) -> R {
        let ranked = |other: Value| {
            json!({
                "table": "merges",
                "fields": [
                    { "column": "repo", "type": "string", "as_name": "repo" },
                    { "agg": "count", "type": "int", "as_name": "merged" }
                ],
                "group_by": ["repo"],
                "top": { "by": "merged", "n": 5, "other": other }
            })
        };
        self.stored(
            DefinitionKind::Metric,
            "folded",
            &ranked(json!("All other repos")),
        )
        .await?;
        self.stored(DefinitionKind::Metric, "dropped", &ranked(json!(false)))
            .await?;
        let ordered = |field: &str| {
            json!({
                "table": "merges",
                "fields": [
                    { "column": "repo", "type": "string", "as_name": "repo" },
                    { "agg": "count", "type": "int", "as_name": "merged" }
                ],
                "group_by": ["repo"],
                "order_by": { "field": field, "direction": "desc" }
            })
        };
        self.stored(DefinitionKind::Metric, "by-measure", &ordered("merged"))
            .await?;
        self.stored(DefinitionKind::Metric, "by-group", &ordered("repo"))
            .await?;
        self.stored(
            DefinitionKind::Metric,
            "combined",
            &json!({
                "combine": { "a": "folded", "b": "dropped" },
                "group_by": ["repo"],
                "fields": [{ "as_name": "merged", "field": "a.merged" }]
            }),
        )
        .await
    }

    async fn board_drawing(&self, widgets: &[(&str, &str, Option<Value>)]) -> R {
        for (widget, metric, detail) in widgets {
            let mut body = json!({ "type": "table", "metric": metric, "columns": [] });
            if let Some(detail) = detail {
                body["detail"] = detail.clone();
            }
            self.stored(DefinitionKind::Widget, widget, &body).await?;
        }
        let items: Vec<Value> = widgets
            .iter()
            .map(|(widget, ..)| json!({ "widget": widget }))
            .collect();

        self.stored(
            DefinitionKind::Dashboard,
            BOARD,
            &json!({ "title": "Board", "items": items }),
        )
        .await
    }
}

#[tokio::test]
async fn each_listed_widget_says_if_it_has_records_and_how_its_metric_ranks_and_orders() -> R {
    let harness = Harness::new();
    harness.ranked_metrics().await?;
    let folded = json!({ "column": "repo", "by": "merged", "other": "All other repos" });
    let dropped = json!({ "column": "repo", "by": "merged" });
    let cases = [
        (("folded-widget", "folded", None), true, folded),
        (("dropped-widget", "dropped", None), true, dropped.clone()),
        (("combined-widget", "combined", None), false, Value::Null),
        (
            ("combined-with-detail", "combined", Some(json!("dropped"))),
            true,
            Value::Null,
        ),
        (
            (
                "combined-with-details",
                "combined",
                Some(json!(["dropped", "folded"])),
            ),
            true,
            Value::Null,
        ),
        (
            ("detail-combined", "dropped", Some(json!("combined"))),
            false,
            dropped.clone(),
        ),
        (
            (
                "details-with-a-composite",
                "combined",
                Some(json!(["dropped", "combined"])),
            ),
            false,
            Value::Null,
        ),
        (
            ("detail-missing", "dropped", Some(json!("never-stored"))),
            false,
            dropped.clone(),
        ),
        (
            (
                "details-with-a-missing-one",
                "dropped",
                Some(json!(["folded", "never-stored"])),
            ),
            false,
            dropped,
        ),
        (("by-measure-widget", "by-measure", None), true, Value::Null),
        (("by-group-widget", "by-group", None), true, Value::Null),
    ];
    let orders_by_measure = |widget: &str| widget == "by-measure-widget";
    let widgets: Vec<_> = cases.iter().map(|(widget, ..)| widget.clone()).collect();
    harness.board_drawing(&widgets).await?;

    let (status, listed) = harness.listed().await?;

    assert_eq!(status, StatusCode::OK, "{listed}");
    let drawn = listed["items"].as_array().cloned().unwrap_or_default();
    assert_eq!(drawn.len(), cases.len(), "every widget is listed: {listed}");
    for (((widget, ..), records, top), drawn) in cases.iter().zip(&drawn) {
        assert_eq!(drawn["id"], json!(widget), "{drawn}");
        assert_eq!(drawn["records"], json!(records), "{widget}: {drawn}");
        assert_eq!(
            drawn.get("top").cloned().unwrap_or(Value::Null),
            *top,
            "{widget}: {drawn}"
        );
        assert_eq!(
            drawn
                .get("orders_by_measure")
                .cloned()
                .unwrap_or(json!(false)),
            json!(orders_by_measure(widget)),
            "{widget}: {drawn}"
        );
    }

    Ok(())
}

#[tokio::test]
async fn each_listed_chart_names_its_series_as_the_service_checks_them() -> R {
    let harness = Harness::new();
    let daily = json!({
        "dataset": "commits",
        "time": { "field": "occurred_at" },
        "fields": [
            { "agg": "count", "type": "int", "as_name": "total" },
            { "field": "lines", "type": "int", "agg": "sum", "as_name": "lines_added", "label": "Lines" }
        ]
    });
    harness
        .stored(DefinitionKind::Metric, "daily", &daily)
        .await?;
    let cases = [
        (
            "several",
            json!({ "type": "line", "metric": "daily", "x": "bucket", "y": ["total", "lines_added"] }),
            Some(json!({ "values": ["Total", "Lines"] })),
        ),
        (
            "compared",
            json!({ "type": "bar", "metric": "daily", "x": "bucket", "y": "lines_added", "compare": true }),
            Some(json!({ "values": ["Lines"], "previous": "Previous period" })),
        ),
        (
            "split",
            json!({ "type": "area", "metric": "daily", "x": "bucket", "y": "total", "series": "lines_added" }),
            None,
        ),
        (
            "tabled",
            json!({ "type": "table", "metric": "daily", "columns": ["total"] }),
            None,
        ),
    ];
    for (widget, body, _) in &cases {
        harness.stored(DefinitionKind::Widget, widget, body).await?;
    }
    let items: Vec<Value> = cases
        .iter()
        .map(|(widget, ..)| json!({ "widget": widget }))
        .collect();
    harness
        .stored(
            DefinitionKind::Dashboard,
            BOARD,
            &json!({ "title": "Board", "items": items }),
        )
        .await?;

    let (status, listed) = harness.listed().await?;

    assert_eq!(status, StatusCode::OK, "{listed}");
    let widgets = listed["items"].as_array().cloned().unwrap_or_default();
    assert_eq!(widgets.len(), cases.len(), "{listed}");
    for ((widget, _, names), drawn) in cases.iter().zip(&widgets) {
        assert_eq!(
            drawn.get("series_names"),
            names.as_ref(),
            "{widget}: {drawn}"
        );
    }

    Ok(())
}
