use std::sync::Arc;

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::http::{Request, StatusCode};
use clickhouse::test::{Mock, handlers};
use serde_json::json;
use toolkit::api::OpenApiRegistryImpl;
use tower::ServiceExt as _;

use super::*;
use crate::v3::api::AppState;
use crate::v3::chat::{ChatClient, Proposal, Proposed};
use crate::v3::domain::datasets::Datasets as _;
use crate::v3::domain::definition::{Definitions as _, Lookup as _};
use crate::v3::store::definitions::memory::MemoryDefinitions;

struct TestHarness {
    mock: Mock,
    router: Router,
    definitions: Arc<MemoryDefinitions>,
    records: tokio::sync::mpsc::Receiver<insight_audit::Record>,
}

fn proposed(name: &str, body: serde_json::Value) -> Proposed {
    Proposed {
        id: None,
        name: name.to_owned(),
        body,
    }
}

fn replacing(id: &str, name: &str, body: serde_json::Value) -> Proposed {
    Proposed {
        id: Some(id.to_owned()),
        ..proposed(name, body)
    }
}

fn a_ready_dataset(url: &str) -> crate::v3::api::Datasets {
    let rows = crate::v3::store::datasets::memory::MemoryDatasets::at(chrono::Utc::now());
    let name = crate::v3::domain::definition::DefinitionId::parse("commits")
        .unwrap_or_else(|error| panic!("the name parses: {error}"));
    let declaration = json!({
        "title": "Commits",
        "fields": [
            { "name": "author_email", "path": "author_email", "type": "string" },
            { "name": "day", "path": "day", "type": "string" },
            { "name": "lines", "path": "lines", "type": "int" }
        ]
    });

    futures::executor::block_on(async {
        let attempt = rows
            .take_create(&name, &declaration)
            .await
            .unwrap_or_else(|error| panic!("the dataset is claimed: {error}"))
            .attempt();
        for written in [
            crate::v3::domain::datasets::Finish::Provisioned("ds_commits_1".to_owned()),
            crate::v3::domain::datasets::Finish::Ready,
        ] {
            rows.finish(&name, &attempt.token, written)
                .await
                .unwrap_or_else(|error| panic!("the dataset is published: {error}"));
        }
    });

    crate::v3::api::Datasets::new(
        std::sync::Arc::new(rows),
        crate::v3::store::dataset_tables::DatasetTables::new(insight_clickhouse::Client::new(
            insight_clickhouse::Config::new(url, "insight_datasets"),
        )),
        "insight_datasets".to_owned(),
        50,
    )
}

impl TestHarness {
    async fn new(chat: ChatClient) -> Self {
        Self::with_metrics(chat, None).await
    }

    #[expect(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "the harness mirrors the async one"
    )]
    async fn with_metrics(chat: ChatClient, metrics: Option<&str>) -> Self {
        let mut mock = Mock::new();
        mock.non_exhaustive();
        let openapi = OpenApiRegistryImpl::new();
        let url = mock.url();
        let definitions = Arc::new(MemoryDefinitions::new());
        let (emitter, records) = insight_audit::Emitter::recording(crate::v3::api::audit::SERVICE);
        let state = Arc::new(
            AppState::new(
                crate::v3::domain::query::metric_query::Warehouse::for_tests(
                    insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                        metrics.unwrap_or(url),
                        "insight",
                    )),
                    crate::v3::domain::query::metric_query::People::new("identity"),
                ),
                definitions.clone(),
                chat,
                crate::v3::store::identity::IdentityClient::fixed(true),
                a_ready_dataset(url),
                crate::v3::store::catalog::Catalog::fixed(Vec::new()),
            )
            .with_audit(emitter),
        );
        let router = crate::v3::api::definitions::register_routes(Router::new(), &openapi, &state);
        let router = register_routes(router, &openapi, state);

        Self {
            mock,
            router,
            definitions,
            records,
        }
    }

    fn audited(&mut self) -> Vec<(&'static str, String, String)> {
        let mut seen = Vec::new();
        while let Ok(record) = self.records.try_recv() {
            let event = record
                .envelope()
                .unwrap_or_else(|error| panic!("a record holds an envelope: {error}"));
            seen.push((
                event.action.as_str(),
                event.target.target_type,
                event.target.id,
            ));
        }
        seen
    }

    fn queue_chat_context(&self) {
        self.mock.add(handlers::provide(Vec::<String>::new()));
    }

    async fn holds_any(&self, kind: DefinitionKind) -> bool {
        !self
            .definitions
            .list(kind)
            .await
            .unwrap_or_else(|error| panic!("the store must answer: {error}"))
            .is_empty()
    }

    async fn stored(&self, kind: DefinitionKind, id: &str) -> serde_json::Value {
        let parsed = crate::v3::domain::definition::DefinitionId::parse(id)
            .unwrap_or_else(|error| panic!("the id must parse: {error}"));

        self.definitions
            .get(kind, &parsed)
            .await
            .unwrap_or_else(|error| panic!("the store must answer: {error}"))
            .unwrap_or_else(|| panic!("nothing stored under {id}"))
    }

    async fn seed(&self, kind: DefinitionKind, id: &str, body: serde_json::Value) {
        let parsed = crate::v3::domain::definition::DefinitionId::parse(id)
            .unwrap_or_else(|error| panic!("the id must parse: {error}"));

        self.definitions
            .seed(kind, &parsed, &body)
            .await
            .unwrap_or_else(|error| panic!("the store must accept it: {error}"));
    }

    async fn post_chat(&self, message: &str) -> TestResponse {
        let request = Request::builder()
            .header("authorization", "Bearer synthetic-token")
            .method("POST")
            .uri("/v1/chat")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({ "message": message }))
                    .unwrap_or_else(|error| panic!("test JSON must serialize: {error}")),
            ))
            .unwrap_or_else(|error| panic!("test request must be valid: {error}"));

        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .unwrap_or_else(|error| panic!("router must respond: {error}"));

        TestResponse::from_response(response).await
    }
}

struct TestResponse {
    status: StatusCode,
    body: Bytes,
}

impl TestResponse {
    async fn from_response(response: axum::response::Response) -> Self {
        let status = response.status();
        let body = to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap_or_else(|error| panic!("response body must be readable: {error}"));

        Self { status, body }
    }

    fn status(&self) -> StatusCode {
        self.status
    }

    #[expect(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "the harness mirrors the async one"
    )]
    async fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|error| panic!("response body must be JSON: {error}"))
    }
}

fn reported_id(written: &serde_json::Value) -> String {
    written["id"]
        .as_str()
        .unwrap_or_else(|| panic!("an id is reported: {written}"))
        .to_owned()
}

fn empty_answer_proposal() -> Proposal {
    Proposal::Answer {
        reply: "Here is who has committed the most overall.".to_owned(),
        query: Some(
            serde_json::from_value(json!({
                                "dataset": "commits",
                "fields": [{ "field": "author_email", "type": "string", "as_name": "author" }],
                "group_by": ["author"],
                "filters": []
            }))
            .unwrap_or_else(|error| panic!("test query must parse: {error}")),
        ),
    }
}

fn single_existing_widget_proposal() -> Proposal {
    Proposal::Create {
        reply: "ok".to_owned(),
        metric: Some(proposed(
            "m",
            json!({
                "dataset": "commits",
                "fields": [{ "field": "day", "type": "string", "as_name": "day" }]
            }),
        )),
        widgets: vec![replacing(
            "commits_table",
            "Commits table",
            json!({ "type": "table", "metric": "m", "columns": ["day"] }),
        )],
        dashboard: None,
    }
}

#[tokio::test]
async fn an_item_carrying_a_stored_id_replaces_it_and_is_reported_as_updated() {
    let mut harness = TestHarness::new(ChatClient::scripted(single_existing_widget_proposal)).await;
    let first = json!({
        "dataset": "commits",
        "fields": [{ "field": "day", "type": "string", "as_name": "day" }]
    });
    harness
        .seed(DefinitionKind::Metric, "was_here_first", first)
        .await;
    harness
        .seed(
            DefinitionKind::Widget,
            "commits_table",
            json!({ "type": "table", "metric": "was_here_first", "columns": ["day"] }),
        )
        .await;
    harness.queue_chat_context();

    let response = harness.post_chat("commits_table").await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.json().await;

    assert_eq!(
        body["updated"]["widgets"],
        json!([{ "id": "commits_table", "name": "Commits table" }])
    );
    assert_eq!(body["created"]["widgets"], json!([]));
    let metric = reported_id(&body["created"]["metric"]);
    assert_ne!(metric, "m", "a created item is given an id of its own");
    let stored = harness
        .stored(DefinitionKind::Widget, "commits_table")
        .await;
    assert_eq!(
        stored["metric"],
        json!(metric),
        "the widget must draw the metric the same proposal created"
    );
    let mut audited = harness.audited();
    audited.sort();
    let mut expected = vec![
        (
            insight_audit::Action::DefinitionCreated.as_str(),
            "metric".to_owned(),
            metric,
        ),
        (
            insight_audit::Action::DefinitionUpdated.as_str(),
            "widget".to_owned(),
            "commits_table".to_owned(),
        ),
    ];
    expected.sort();
    assert_eq!(audited, expected, "a replaced item is audited as updated");
}

fn a_widget_replacing_an_id_nobody_holds() -> Proposal {
    Proposal::Create {
        reply: "ok".to_owned(),
        metric: Some(proposed(
            "m",
            json!({
                "dataset": "commits",
                "fields": [{ "field": "day", "type": "string", "as_name": "day" }]
            }),
        )),
        widgets: vec![replacing(
            "nowhere",
            "Chart",
            json!({ "type": "table", "metric": "m", "columns": ["day"] }),
        )],
        dashboard: None,
    }
}

#[tokio::test]
async fn an_item_replacing_an_id_nobody_holds_stores_none_of_the_proposal() {
    let harness =
        TestHarness::new(ChatClient::scripted(a_widget_replacing_an_id_nobody_holds)).await;
    harness.queue_chat_context();

    let refused = harness.post_chat("change the chart").await;

    assert_eq!(refused.status(), StatusCode::NOT_FOUND);
    assert!(!harness.holds_any(DefinitionKind::Metric).await);
    assert!(!harness.holds_any(DefinitionKind::Widget).await);
}

fn whole_board_proposal() -> Proposal {
    Proposal::Create {
        reply: "here it is".to_owned(),
        metric: Some(proposed(
            "Delivery metric",
            json!({
                "dataset": "commits",
                "fields": [
                    { "field": "day", "type": "string", "as_name": "day" },
                    { "field": "lines", "type": "int", "agg": "sum", "as_name": "lines" }
                ],
                "group_by": ["day"]
            }),
        )),
        widgets: vec![
            proposed(
                "Delivery",
                json!({
                    "type": "table",
                    "metric": "Delivery metric",
                    "columns": ["day", "lines"]
                }),
            ),
            proposed(
                "Delivery line",
                json!({ "type": "line", "metric": "Delivery metric", "x": "day", "y": "lines" }),
            ),
        ],
        dashboard: Some(proposed(
            "Delivery board",
            json!({ "title": "delivery", "items": [{ "widget": "Delivery" }, { "heading": "Trend" }, { "widget": "Delivery line" }] }),
        )),
    }
}

#[tokio::test]
async fn a_proposal_lands_with_ids_and_its_items_point_at_each_other_by_them() {
    let mut harness = TestHarness::new(ChatClient::scripted(whole_board_proposal)).await;

    harness.queue_chat_context();

    let response = harness.post_chat("delivery report").await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.json().await;

    let created = &body["created"];
    assert_eq!(created["metric"]["name"], "Delivery metric");
    assert_eq!(created["dashboard"]["name"], "Delivery board");
    let metric = reported_id(&created["metric"]);
    let widgets: Vec<String> = created["widgets"]
        .as_array()
        .unwrap_or_else(|| panic!("widgets are listed: {body}"))
        .iter()
        .map(reported_id)
        .collect();
    let dashboard = reported_id(&created["dashboard"]);
    assert_eq!(widgets.len(), 2, "{body}");
    assert_eq!(
        body["updated"],
        json!({ "metric": null, "widgets": [], "dashboard": null })
    );

    for widget in &widgets {
        let stored = harness.stored(DefinitionKind::Widget, widget).await;
        assert_eq!(stored["metric"], json!(metric), "widget {widget}: {stored}");
    }
    let board = harness.stored(DefinitionKind::Dashboard, &dashboard).await;
    assert_eq!(
        board["items"],
        json!([{ "widget": widgets[0] }, { "heading": "Trend" }, { "widget": widgets[1] }])
    );
    let mut expected = vec![(
        insight_audit::Action::DefinitionCreated.as_str(),
        "metric".to_owned(),
        metric,
    )];
    expected.extend(widgets.iter().map(|widget| {
        (
            insight_audit::Action::DefinitionCreated.as_str(),
            "widget".to_owned(),
            widget.clone(),
        )
    }));
    expected.push((
        insight_audit::Action::DefinitionCreated.as_str(),
        "dashboard".to_owned(),
        dashboard,
    ));
    let mut audited = harness.audited();
    audited.sort();
    expected.sort();
    assert_eq!(audited, expected, "each stored item is audited once");
}

#[tokio::test]
async fn an_instance_with_no_key_refuses_the_ask_rather_than_inventing_a_reply() {
    let harness = TestHarness::new(ChatClient::keyless()).await;

    harness.queue_chat_context();

    let response = harness.post_chat("delivery report").await;

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

async fn upstream_returning(
    result: serde_json::Value,
) -> Result<(String, tokio::task::JoinHandle<Result<(), std::io::Error>>), Box<dyn std::error::Error>>
{
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let router = Router::new().route(
        "/",
        axum::routing::post(move || {
            let result = result.clone();
            async move { axum::Json(result) }
        }),
    );

    Ok((
        format!("http://{address}"),
        tokio::spawn(async move { axum::serve(listener, router).await }),
    ))
}

#[tokio::test]
async fn an_answer_whose_query_found_nothing_says_there_is_no_data()
-> Result<(), Box<dyn std::error::Error>> {
    let (metrics, server) = upstream_returning(json!({
        "meta": [{ "name": "author", "type": "String" }],
        "data": []
    }))
    .await?;
    let harness =
        TestHarness::with_metrics(ChatClient::scripted(empty_answer_proposal), Some(&metrics))
            .await;
    harness.queue_chat_context();

    let response = harness.post_chat("who has committed the most?").await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.json().await;

    assert_eq!(
        body["reply"],
        "No data: that query returned no rows from commits."
    );
    server.abort();

    Ok(())
}

#[tokio::test]
async fn an_answer_with_rows_keeps_the_reply_it_came_with() -> Result<(), Box<dyn std::error::Error>>
{
    let (metrics, server) = upstream_returning(json!({
        "meta": [{ "name": "author", "type": "String" }],
        "data": [{ "author": "Liam Nguyen" }]
    }))
    .await?;
    let harness =
        TestHarness::with_metrics(ChatClient::scripted(empty_answer_proposal), Some(&metrics))
            .await;
    harness.queue_chat_context();

    let response = harness.post_chat("who has committed the most?").await;
    let body = response.json().await;

    assert_eq!(body["reply"], "Here is who has committed the most overall.");
    assert_eq!(body["result"]["rows"][0][0], "Liam Nguyen");
    server.abort();

    Ok(())
}

fn a_widget_naming_a_column_the_metric_lacks() -> Proposal {
    Proposal::Create {
        reply: "ok".to_owned(),
        metric: Some(proposed(
            "m",
            json!({
                "dataset": "commits",
                "fields": [{ "field": "day", "type": "string", "as_name": "day" }]
            }),
        )),
        widgets: vec![proposed(
            "chart",
            json!({ "type": "table", "metric": "m", "columns": ["nowhere"] }),
        )],
        dashboard: None,
    }
}

fn a_metric_that_cannot_be_read_as_a_query() -> Proposal {
    Proposal::Create {
        reply: "ok".to_owned(),
        metric: Some(proposed("m", json!({ "dataset": "commits" }))),
        widgets: Vec::new(),
        dashboard: None,
    }
}

#[tokio::test]
async fn a_proposal_with_one_refused_body_stores_none_of_it() {
    let mut harness = TestHarness::new(ChatClient::scripted(
        a_widget_naming_a_column_the_metric_lacks,
    ))
    .await;
    harness.queue_chat_context();

    let refused = harness.post_chat("build me a board").await;

    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    assert!(
        !harness.holds_any(DefinitionKind::Metric).await,
        "the metric of a refused batch must not be stored"
    );
    assert!(!harness.holds_any(DefinitionKind::Widget).await);
    assert!(
        harness.audited().is_empty(),
        "a refused batch emits nothing"
    );
}

#[tokio::test]
async fn a_proposed_metric_that_cannot_be_read_as_a_query_is_refused_before_it_is_stored() {
    let harness = TestHarness::new(ChatClient::scripted(
        a_metric_that_cannot_be_read_as_a_query,
    ))
    .await;
    harness.queue_chat_context();

    let refused = harness.post_chat("build me a metric").await;

    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    assert!(!harness.holds_any(DefinitionKind::Metric).await);
}

fn chatting() -> crate::v3::domain::access::PersonId {
    crate::v3::domain::access::PersonId::new(uuid::Uuid::nil())
}

fn someone_else() -> crate::v3::domain::access::PersonId {
    crate::v3::domain::access::PersonId::new(uuid::Uuid::from_u128(2))
}

fn a_new_board() -> Proposal {
    Proposal::Create {
        reply: "ok".to_owned(),
        metric: None,
        widgets: Vec::new(),
        dashboard: Some(proposed(
            "Board",
            json!({ "title": "Board", "widgets": [] }),
        )),
    }
}

fn replacing_their_board() -> Proposal {
    Proposal::Create {
        reply: "ok".to_owned(),
        metric: None,
        widgets: Vec::new(),
        dashboard: Some(replacing(
            "theirs",
            "Mine now",
            json!({ "title": "Mine now", "widgets": [] }),
        )),
    }
}

impl TestHarness {
    async fn owned_by(&self, id: &str, owner: crate::v3::domain::access::PersonId) {
        let parsed = crate::v3::domain::definition::DefinitionId::parse(id)
            .unwrap_or_else(|error| panic!("the id must parse: {error}"));

        self.definitions
            .seed_owned(&parsed, &json!({ "title": id, "widgets": [] }), owner)
            .await
            .unwrap_or_else(|error| panic!("the store must accept it: {error}"));
    }
}

#[tokio::test]
async fn a_dashboard_the_assistant_creates_is_the_callers() {
    use crate::v3::domain::dashboards::DashboardCatalogue as _;

    let harness = TestHarness::new(ChatClient::scripted(a_new_board)).await;
    harness.queue_chat_context();

    let response = harness.post_chat("make me a board").await;

    assert_eq!(response.status(), StatusCode::OK);
    let id = reported_id(&response.json().await["created"]["dashboard"]);
    let parsed = crate::v3::domain::definition::DefinitionId::parse(&id)
        .unwrap_or_else(|error| panic!("the id must parse: {error}"));
    let standing = harness
        .definitions
        .standing(
            &parsed,
            crate::v3::domain::access::Caller::admin(chatting()),
        )
        .await
        .unwrap_or_else(|error| panic!("the store must answer: {error}"));
    assert_eq!(
        standing.map(|held| held.owner),
        Some(crate::v3::domain::access::Owner::Person(chatting()))
    );
}

#[tokio::test]
async fn replacing_a_dashboard_the_caller_cannot_see_is_refused_as_missing() {
    let harness = TestHarness::new(ChatClient::scripted(replacing_their_board)).await;
    harness.owned_by("theirs", someone_else()).await;
    harness.queue_chat_context();

    let refused = harness.post_chat("rename their board").await;

    assert_eq!(refused.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        harness.stored(DefinitionKind::Dashboard, "theirs").await["title"],
        json!("theirs")
    );
}

#[tokio::test]
async fn replacing_a_dashboard_shared_with_the_caller_is_refused_to_a_viewer() {
    let harness = TestHarness::new(ChatClient::scripted(replacing_their_board)).await;
    harness.owned_by("theirs", someone_else()).await;
    let parsed = crate::v3::domain::definition::DefinitionId::parse("theirs")
        .unwrap_or_else(|error| panic!("the id must parse: {error}"));
    harness
        .definitions
        .seed_viewer(&parsed, chatting(), someone_else())
        .await
        .unwrap_or_else(|error| panic!("the store must share it: {error}"));
    harness.queue_chat_context();

    let refused = harness.post_chat("rename their board").await;

    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        harness.stored(DefinitionKind::Dashboard, "theirs").await["title"],
        json!("theirs")
    );
}
