use std::sync::{Arc, Mutex};

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse as _;
use axum::routing::post;
use axum::{Json, Router};
use chrono::{TimeZone as _, Utc};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use crate::v3::api::AppState;
use crate::v3::api::dashboard_widgets::register_routes;
use crate::v3::api::metric_drilldown::tests::no_table_found;
use crate::v3::chat::ChatClient;
use crate::v3::domain::definition::{DefinitionId, DefinitionKind};
use crate::v3::domain::query::metric_query::{People, Warehouse};
use crate::v3::domain::record_link::RecordLinks;
use crate::v3::store::definitions::memory::MemoryDefinitions;
use crate::v3::store::identity::IdentityClient;

mod details;
mod narrowing;
mod window;

type Seen = Arc<Mutex<Vec<String>>>;

const BOARD: &str = "board";

struct Harness {
    router: Router,
    definitions: Arc<MemoryDefinitions>,
    seen: Seen,
}

async fn warehouse() -> (String, Seen) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|error| panic!("the warehouse must bind: {error}"));
    let address = listener
        .local_addr()
        .unwrap_or_else(|error| panic!("the warehouse must have an address: {error}"));
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = seen.clone();
    let router = Router::new().route(
        "/",
        post(move |sql: String| {
            let recorded = recorded.clone();
            async move {
                if let Some(empty) = no_table_found(&sql) {
                    return empty;
                }
                if let Ok(mut recorded) = recorded.lock() {
                    recorded.push(sql);
                }
                let row = |team: &str| {
                    json!({
                        "team": team, "outcome": "pass", "total": "3",
                        "__drilldown_flag": 0, "__drilldown_key": team,
                        "__drilldown_tie0": team, "__drilldown_tie1": "pass", "__drilldown_tie2": "3"
                    })
                };
                Json(json!({ "meta": [], "data": [row("core"), row("web")] })).into_response()
            }
        }),
    );
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    (format!("http://{address}"), seen)
}

fn commits() -> Value {
    json!({
        "title": "Commits",
        "fields": [
            { "name": "team", "path": "team", "type": "string" },
            { "name": "outcome", "path": "outcome", "type": "string" },
            { "name": "lines", "path": "lines", "type": "int" },
            { "name": "occurred_at", "path": "occurred_at", "type": "datetime" }
        ]
    })
}

fn metrics() -> [(&'static str, Value); 7] {
    let count = json!({ "agg": "count", "type": "int", "as_name": "total" });
    let team = json!({ "field": "team", "type": "string", "as_name": "team" });
    let outcome = json!({ "field": "outcome", "type": "string", "as_name": "outcome" });
    [
        (
            "per-outcome",
            json!({
                "dataset": "commits",
                "fields": [team, outcome, count],
                "group_by": ["team", "outcome"]
            }),
        ),
        (
            "per-team",
            json!({ "dataset": "commits", "fields": [team, count], "group_by": ["team"] }),
        ),
        (
            "per-lines",
            json!({
                "dataset": "commits",
                "fields": [{ "field": "lines", "type": "int", "as_name": "lines" }, count],
                "group_by": ["lines"]
            }),
        ),
        (
            "per-day",
            json!({ "dataset": "commits", "time": { "field": "occurred_at" }, "fields": [count] }),
        ),
        (
            "per-month",
            json!({
                "dataset": "commits", "time": { "field": "occurred_at" }, "grain": "month",
                "fields": [count]
            }),
        ),
        (
            "per-day-capped",
            json!({
                "dataset": "commits", "time": { "field": "occurred_at" }, "max_range": "P31D",
                "fields": [count]
            }),
        ),
        (
            "per-size",
            json!({
                "dataset": "commits",
                "fields": [{ "field": "team", "type": "string", "as_name": "bucket" }, count],
                "group_by": ["bucket"]
            }),
        ),
    ]
}

fn widgets() -> [(&'static str, Value); 10] {
    [
        (
            "by-team",
            json!({ "type": "bar", "metric": "per-outcome", "x": "team", "y": "total" }),
        ),
        (
            "stacked",
            json!({
                "type": "bar", "metric": "per-outcome", "x": "team", "y": "total", "series": "outcome"
            }),
        ),
        (
            "detailed",
            json!({
                "type": "bar", "metric": "per-outcome", "x": "team", "y": "total",
                "series": "outcome", "detail": "per-team"
            }),
        ),
        (
            "by-lines",
            json!({ "type": "bar", "metric": "per-lines", "x": "lines", "y": "total" }),
        ),
        (
            "daily",
            json!({ "type": "bar", "metric": "per-day", "x": "bucket", "y": "total" }),
        ),
        (
            "monthly",
            json!({ "type": "bar", "metric": "per-month", "x": "bucket", "y": "total" }),
        ),
        (
            "monthly-detailed",
            json!({
                "type": "bar", "metric": "per-month", "x": "bucket", "y": "total",
                "detail": "per-day"
            }),
        ),
        (
            "daily-detailed-monthly",
            json!({
                "type": "bar", "metric": "per-day", "x": "bucket", "y": "total",
                "detail": "per-month"
            }),
        ),
        (
            "capped-daily",
            json!({ "type": "bar", "metric": "per-day-capped", "x": "bucket", "y": "total" }),
        ),
        (
            "by-size",
            json!({ "type": "bar", "metric": "per-size", "x": "bucket", "y": "total" }),
        ),
    ]
}

impl Harness {
    async fn new(administrator: bool) -> Self {
        Self::linked(administrator, RecordLinks::default()).await
    }

    async fn linked(administrator: bool, links: RecordLinks) -> Self {
        let (url, seen) = warehouse().await;
        let definitions = Arc::new(MemoryDefinitions::new());
        let state = Arc::new(
            AppState::new(
                Warehouse::for_tests(
                    insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                        &url, "insight",
                    )),
                    People::new("identity"),
                ),
                definitions.clone(),
                ChatClient::keyless(),
                IdentityClient::fixed(administrator),
                crate::v3::api::Datasets::holding(&url, &[("commits", commits())]),
                crate::v3::store::catalog::Catalog::fixed(Vec::new()),
            )
            .with_record_links(links),
        );
        let openapi = toolkit::api::OpenApiRegistryImpl::new();
        let harness = Self {
            router: register_routes(Router::new(), &openapi, &state),
            definitions,
            seen,
        };
        harness.board().await;

        harness
    }

    async fn stored(&self, kind: DefinitionKind, id: &str, body: &Value) {
        let parsed =
            DefinitionId::parse(id).unwrap_or_else(|error| panic!("test id must parse: {error}"));
        self.definitions
            .seed(kind, &parsed, body)
            .await
            .unwrap_or_else(|error| panic!("the store must accept {id}: {error}"));
    }

    async fn board(&self) {
        for (id, body) in metrics() {
            self.stored(DefinitionKind::Metric, id, &body).await;
        }
        let mut items = Vec::new();
        for (id, body) in widgets() {
            self.stored(DefinitionKind::Widget, id, &body).await;
            items.push(json!({ "widget": id }));
        }
        self.stored(
            DefinitionKind::Dashboard,
            BOARD,
            &json!({ "title": "Board", "items": items }),
        )
        .await;
    }

    async fn drill(&self, widget: &str, asked: &Value) -> (StatusCode, Value) {
        let request = Request::builder()
            .method("POST")
            .uri(format!("/v1/dashboards/{BOARD}/widgets/{widget}/drilldown"))
            .header("authorization", "Bearer synthetic-token")
            .header("content-type", "application/json")
            .body(Body::from(asked.to_string()))
            .unwrap_or_else(|error| panic!("test request must be valid: {error}"));
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .unwrap_or_else(|error| panic!("router must respond: {error}"));
        let status = response.status();
        let body = to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap_or_else(|error| panic!("response body must be readable: {error}"));

        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    fn reads(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap_or_else(|error| panic!("the recording must be readable: {error}"))
            .clone()
    }

    fn last_read(&self) -> String {
        self.reads().last().cloned().unwrap_or_default()
    }
}

fn narrowed(sql: &str) -> &str {
    let from = sql.rfind(") AS __m").unwrap_or_default();
    let to = sql.rfind(" ORDER BY ").unwrap_or(sql.len());
    &sql[from..to]
}

fn field_of(body: &Value) -> &str {
    body["context"]["field_violations"][0]["field"]
        .as_str()
        .unwrap_or_default()
}

fn millis(year: i32, month: u32, day: u32) -> i64 {
    Utc.with_ymd_and_hms(year, month, day, 0, 0, 0)
        .single()
        .unwrap_or_else(|| panic!("{year}-{month}-{day} is one instant"))
        .timestamp_millis()
}
