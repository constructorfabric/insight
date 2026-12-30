use std::sync::{Arc, Mutex};

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use crate::v3::api::AppState;
use crate::v3::api::dashboard_widgets::register_routes;
use crate::v3::chat::ChatClient;
use crate::v3::domain::definition::{DefinitionId, DefinitionKind};
use crate::v3::domain::query::metric_query::{People, Warehouse};
use crate::v3::store::definitions::memory::MemoryDefinitions;
use crate::v3::store::identity::IdentityClient;

type Seen = Arc<Mutex<Vec<String>>>;

const BOARD: &str = "board";
const TEAMS: usize = 40;
const DAYS: usize = 30;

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
                let undated = sql.contains("countIf(isNull(");
                if let Ok(mut recorded) = recorded.lock() {
                    recorded.push(sql);
                }
                if undated {
                    return Json(json!({"meta": [], "data": [{"newest": null, "undated": "0"}]}));
                }

                let rows: Vec<Value> = (0..TEAMS)
                    .flat_map(|team| {
                        (1..=DAYS).map(move |day| {
                            json!({
                                "bucket": format!("2026-09-{day:02} 00:00:00"),
                                "team": format!("team-{team}"),
                                "total": "1"
                            })
                        })
                    })
                    .collect();
                Json(json!({
                    "meta": [
                        {"name": "bucket", "type": "DateTime"},
                        {"name": "team", "type": "String"},
                        {"name": "total", "type": "UInt64"}
                    ],
                    "data": rows
                }))
            }
        }),
    );
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    (format!("http://{address}"), seen)
}

struct Harness {
    router: Router,
    seen: Seen,
}

impl Harness {
    async fn new() -> Self {
        let (url, seen) = warehouse().await;
        let definitions = Arc::new(MemoryDefinitions::new());
        let commits = json!({
            "title": "Commits",
            "fields": [
                { "name": "team", "path": "team", "type": "string" },
                { "name": "occurred_at", "path": "occurred_at", "type": "datetime" }
            ]
        });
        let state = Arc::new(AppState::new(
            Warehouse::for_tests(
                insight_clickhouse::Client::new(insight_clickhouse::Config::new(&url, "insight")),
                People::new("identity"),
            ),
            definitions.clone(),
            ChatClient::keyless(),
            IdentityClient::fixed(true),
            crate::v3::api::Datasets::holding(&url, &[("commits", commits)]),
            crate::v3::store::catalog::Catalog::fixed(Vec::new()),
        ));
        let per_team = json!({
            "dataset": "commits",
            "time": { "field": "occurred_at" },
            "fields": [
                { "field": "team", "type": "string", "as_name": "team" },
                { "agg": "count", "type": "int", "as_name": "total" }
            ],
            "group_by": ["team"]
        });
        let stored = [
            (DefinitionKind::Metric, "per-team", per_team),
            (
                DefinitionKind::Widget,
                "trended",
                json!({
                    "type": "table", "metric": "per-team",
                    "columns": ["team", { "column": "total", "show": "sparkline" }]
                }),
            ),
            (
                DefinitionKind::Widget,
                "plain",
                json!({ "type": "table", "metric": "per-team", "columns": ["team", "total"] }),
            ),
            (
                DefinitionKind::Dashboard,
                BOARD,
                json!({ "title": "Board", "items": [{ "widget": "trended" }, { "widget": "plain" }] }),
            ),
        ];
        for (kind, id, body) in stored {
            let parsed = DefinitionId::parse(id)
                .unwrap_or_else(|error| panic!("test id must parse: {error}"));
            definitions
                .seed(kind, &parsed, &body)
                .await
                .unwrap_or_else(|error| panic!("the store must accept {id}: {error}"));
        }
        let openapi = toolkit::api::OpenApiRegistryImpl::new();

        Self {
            router: register_routes(Router::new(), &openapi, &state),
            seen,
        }
    }

    async fn trend_run(&self, widget: &str) -> (Value, String) {
        let request = Request::builder()
            .method("POST")
            .uri(format!("/v1/dashboards/{BOARD}/widgets/{widget}/run"))
            .header("authorization", "Bearer synthetic-token")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "range": "P30D", "bucket": true }).to_string(),
            ))
            .unwrap_or_else(|error| panic!("test request must be valid: {error}"));
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .unwrap_or_else(|error| panic!("router must respond: {error}"));
        assert_eq!(response.status(), StatusCode::OK, "{widget}");
        let body = to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap_or_else(|error| panic!("response body must be readable: {error}"));
        let read = self
            .seen
            .lock()
            .unwrap_or_else(|error| panic!("the recording must be readable: {error}"))
            .iter()
            .rfind(|sql| !sql.contains("countIf(isNull("))
            .cloned()
            .unwrap_or_default();

        (serde_json::from_slice(&body).unwrap_or(Value::Null), read)
    }
}

#[tokio::test]
async fn the_trends_of_a_table_that_fits_the_cap_sized_to_it_are_not_cut_at_the_default_cap() {
    let harness = Harness::new().await;

    let (trended, trended_sql) = harness.trend_run("trended").await;
    let (plain, plain_sql) = harness.trend_run("plain").await;

    let rows = |answer: &Value| answer["rows"].as_array().map_or(0, Vec::len);
    assert_eq!(rows(&trended), TEAMS * DAYS, "{trended_sql}");
    assert_eq!(trended.get("reached_limit"), None, "{trended_sql}");
    assert!(trended_sql.contains("LIMIT 10000"), "{trended_sql}");
    assert_eq!(
        plain.get("reached_limit"),
        Some(&json!(true)),
        "a run of the same rows for a table without a sparkline keeps the default cap: {plain_sql}"
    );
    assert!(!plain_sql.contains("LIMIT 10000"), "{plain_sql}");
}
