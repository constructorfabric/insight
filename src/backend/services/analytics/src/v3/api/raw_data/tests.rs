use std::convert::Infallible;
use std::sync::Arc;
use std::task::Poll;

use axum::body::{Body, to_bytes};
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderValue, Request};
use chrono::{DateTime, Utc};
use clickhouse::test::{Mock, handlers, status};
use futures::stream;
use serde::Deserialize;
use serde_json::json;
use toolkit::api::{OpenApiInfo, OpenApiRegistryImpl};
use toolkit_security::SecurityContext;
use tower::ServiceExt as _;
use uuid::Uuid;

use super::*;
use crate::v3::api::AppState;
use crate::v3::api::admission::{IngestAdmission, MAX_CONCURRENT_WRITES, MAX_REQUEST_BODY_BYTES};
use crate::v3::chat::ChatClient;
use crate::v3::domain::access::TenantId;
use crate::v3::domain::datasets::Datasets as _;
use crate::v3::domain::query::metric_query::Warehouse;
use crate::v3::store::definitions::memory::MemoryDefinitions;

const COLLECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

pub(super) async fn collected(
    recording: handlers::RecordControl<CapturedRawDataRow>,
) -> Vec<CapturedRawDataRow> {
    tokio::time::timeout(COLLECT_TIMEOUT, recording.collect())
        .await
        .unwrap_or_else(|_| panic!("the ClickHouse mock got no insert in {COLLECT_TIMEOUT:?}"))
}

#[derive(Debug, Deserialize, clickhouse::Row)]
pub(super) struct CapturedRawDataRow {
    #[serde(with = "clickhouse::serde::uuid")]
    pub(super) insight_tenant_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    pub(super) id: Uuid,
    pub(super) table_name: String,
    pub(super) raw_data: String,
    #[serde(with = "clickhouse::serde::chrono::datetime64::millis")]
    pub(super) received_at: DateTime<Utc>,
}

async fn a_ready_dataset(url: &str, table: &str) -> crate::v3::api::Datasets {
    a_ready_dataset_in(url, table, &[TenantId::TEST]).await
}

pub(super) async fn a_ready_dataset_in(
    url: &str,
    table: &str,
    tenants: &[TenantId],
) -> crate::v3::api::Datasets {
    let all = crate::v3::store::datasets::memory::MemoryDatasets::at(chrono::Utc::now());
    let name = crate::v3::domain::definition::DefinitionId::parse("synthetic_events")
        .unwrap_or_else(|error| panic!("the name parses: {error}"));
    for tenant in tenants {
        let rows = all.scoped(*tenant);
        let attempt = rows
            .take_create(
                &name,
                &serde_json::json!({ "title": "Events", "fields": [] }),
            )
            .await
            .unwrap_or_else(|error| panic!("the dataset is claimed: {error}"))
            .attempt();
        for written in [
            crate::v3::domain::datasets::Finish::Provisioned(table.to_owned()),
            crate::v3::domain::datasets::Finish::Ready,
        ] {
            rows.finish(&name, &attempt.token, written)
                .await
                .unwrap_or_else(|error| panic!("the dataset is published: {error}"));
        }
    }

    crate::v3::api::Datasets::new(
        Arc::new(all),
        crate::v3::store::dataset_tables::DatasetTables::new(insight_clickhouse::Client::new(
            insight_clickhouse::Config::new(url, "insight_datasets"),
        )),
        "insight_datasets".to_owned(),
        50,
    )
}

fn state(mock: &Mock, datasets: crate::v3::api::Datasets) -> Arc<AppState> {
    state_as(mock, datasets, true)
}

fn state_as(mock: &Mock, datasets: crate::v3::api::Datasets, is_admin: bool) -> Arc<AppState> {
    Arc::new(plain_state(mock, datasets, is_admin))
}

fn plain_state(mock: &Mock, datasets: crate::v3::api::Datasets, is_admin: bool) -> AppState {
    let url = mock.url();
    let definitions = Arc::new(MemoryDefinitions::new());
    AppState::new(
        Warehouse::for_tests(
            insight_clickhouse::Client::new(insight_clickhouse::Config::new(url, "insight")),
            crate::v3::domain::query::metric_query::People::new("identity"),
        ),
        definitions.clone(),
        ChatClient::keyless(),
        crate::v3::store::identity::IdentityClient::fixed(is_admin),
        datasets,
        crate::v3::store::catalog::Catalog::fixed(Vec::new()),
    )
}

pub(super) fn audited(
    mock: &Mock,
    datasets: crate::v3::api::Datasets,
) -> (Router, tokio::sync::mpsc::Receiver<insight_audit::Record>) {
    let (emitter, records) = insight_audit::Emitter::recording("insight-v3-core");
    let state = plain_state(mock, datasets, true).with_audit(emitter);
    let router = register_routes(
        Router::new(),
        &OpenApiRegistryImpl::new(),
        Arc::new(state),
        IngestAdmission::new(),
    );

    (router, records)
}

pub(super) async fn app(mock: &Mock) -> Router {
    let datasets = a_ready_dataset(mock.url(), "ds_synthetic_events_1").await;

    with_datasets(mock, datasets)
}

pub(super) fn with_datasets(mock: &Mock, datasets: crate::v3::api::Datasets) -> Router {
    let openapi = OpenApiRegistryImpl::new();

    register_routes(
        Router::new(),
        &openapi,
        state(mock, datasets),
        IngestAdmission::new(),
    )
}

pub(super) async fn app_as(mock: &Mock, is_admin: bool) -> Router {
    let datasets = a_ready_dataset(mock.url(), "ds_synthetic_events_1").await;
    let openapi = OpenApiRegistryImpl::new();

    register_routes(
        Router::new(),
        &openapi,
        state_as(mock, datasets, is_admin),
        IngestAdmission::new(),
    )
}

pub(super) fn with_bearer(request: Request<Body>) -> Request<Body> {
    with_context(request, crate::v3::api::verified("user", &[]))
}

pub(super) fn with_context(mut request: Request<Body>, ctx: SecurityContext) -> Request<Body> {
    request.headers_mut().insert(
        axum::http::header::AUTHORIZATION,
        HeaderValue::from_static(crate::v3::api::TEST_BEARER),
    );
    request.extensions_mut().insert(ctx);
    request
}

fn record_body() -> Body {
    Body::from(r#"{"dataset":"synthetic_events","raw_data":{"n":1}}"#)
}

fn post(body: Body) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/v1/raw-data")
        .header("content-type", "application/json")
        .body(body)
        .unwrap_or_else(|error| panic!("test request must be valid: {error}"))
}

fn unpollable_body() -> Body {
    Body::from_stream(stream::poll_fn(
        |_| -> Poll<Option<Result<String, Infallible>>> {
            panic!("admission middleware must not poll the request body")
        },
    ))
}

#[tokio::test]
async fn unauthorized_request_does_not_reach_clickhouse() {
    let mock = Mock::new();

    let response = app(&mock)
        .await
        .oneshot(post(Body::from(r#"{"dataset":"a","raw_data":1}"#)))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn authorized_request_commits_the_insert_before_returning_no_content() {
    let mock = Mock::new();
    let recording = mock.add(handlers::record::<CapturedRawDataRow>());
    let body = serde_json::to_vec(&json!({
        "dataset": "synthetic_events",
        "raw_data": [1, {"nested": true}]
    }))
    .unwrap_or_else(|error| panic!("test JSON must serialize: {error}"));

    let response = app(&mock)
        .await
        .oneshot(with_bearer(post(Body::from(body))))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));
    let rows = collected(recording).await;

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(rows.len(), 1);
    assert_ne!(rows[0].id, Uuid::nil());
    assert_eq!(
        rows[0].insight_tenant_id,
        crate::v3::api::Authenticated::TEST_TENANT
    );
    assert_eq!(rows[0].table_name, "synthetic_events");
    assert_eq!(rows[0].raw_data, r#"[1,{"nested":true}]"#);
    assert!(rows[0].received_at <= Utc::now());
}

#[tokio::test]
async fn a_single_record_is_stored_without_an_audit_event() {
    let mock = Mock::new();
    let recording = mock.add(handlers::record::<CapturedRawDataRow>());
    let datasets = a_ready_dataset(mock.url(), "ds_synthetic_events_1").await;
    let (router, mut events) = audited(&mock, datasets);

    let response = router
        .oneshot(with_bearer(post(record_body())))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(collected(recording).await.len(), 1);
    assert!(
        events.try_recv().is_err(),
        "a record loader must not fill the audit queue"
    );
}

pub(super) fn of_tenant(tenant: Uuid) -> SecurityContext {
    SecurityContext::builder()
        .subject_id(crate::v3::api::TEST_SUBJECT)
        .subject_type("user")
        .subject_tenant_id(tenant)
        .build()
        .unwrap_or_else(|error| panic!("the test context builds: {error}"))
}

#[tokio::test]
async fn a_record_carries_the_tenant_of_the_token_and_never_one_from_the_body() {
    let tenants = [
        Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00a1),
        Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00b2),
    ];
    let body = json!({
        "dataset": "synthetic_events",
        "raw_data": { "insight_tenant_id": tenants[1].to_string() },
    })
    .to_string();

    for tenant in tenants {
        let mock = Mock::new();
        let recording = mock.add(handlers::record::<CapturedRawDataRow>());

        let held = TenantId::new(tenant).unwrap_or_else(|| panic!("{tenant} is not nil"));
        let datasets = a_ready_dataset_in(mock.url(), "ds_synthetic_events_1", &[held]).await;
        let response = with_datasets(&mock, datasets)
            .oneshot(with_context(
                post(Body::from(body.clone())),
                of_tenant(tenant),
            ))
            .await
            .unwrap_or_else(|error| panic!("router must respond: {error}"));
        let rows = collected(recording).await;

        assert_eq!(response.status(), StatusCode::NO_CONTENT, "{tenant}");
        let [row] = rows.as_slice() else {
            panic!("one row for {tenant}, got {rows:?}");
        };
        assert_eq!(row.insight_tenant_id, tenant, "the row of {tenant}");
    }
}

#[tokio::test]
async fn a_body_that_names_a_tenant_is_refused_and_stores_nothing() {
    let mock = Mock::new();
    let body = json!({
        "dataset": "synthetic_events",
        "raw_data": {},
        "insight_tenant_id": Uuid::from_u128(0x00b2).to_string(),
    })
    .to_string();

    let response = app(&mock)
        .await
        .oneshot(with_bearer(post(Body::from(body))))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_token_that_names_no_tenant_stores_nothing() {
    let mock = Mock::new();

    let response = app(&mock)
        .await
        .oneshot(with_context(post(record_body()), of_tenant(Uuid::nil())))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_bearer_of_an_administrator_stores_a_record() {
    let mock = Mock::new();
    let recording = mock.add(handlers::record::<CapturedRawDataRow>());

    let response = app_as(&mock, true)
        .await
        .oneshot(with_bearer(post(record_body())))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));
    let rows = collected(recording).await;

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(rows.len(), 1, "the administrator's record should be stored");
}

#[tokio::test]
async fn a_personal_token_stores_a_record_only_with_the_data_write_scope() {
    let cases = [
        ("v3:api v3:mcp", StatusCode::FORBIDDEN),
        ("v3:mcp v3:data-write", StatusCode::NO_CONTENT),
    ];

    for (scope, status) in cases {
        let mock = Mock::new();
        if status == StatusCode::NO_CONTENT {
            let _recording = mock.add(handlers::record::<CapturedRawDataRow>());
        }
        let scopes: Vec<&str> = scope.split_whitespace().collect();
        let ctx = crate::v3::api::verified("api_token", &scopes);

        let response = app_as(&mock, true)
            .await
            .oneshot(with_context(post(record_body()), ctx))
            .await
            .unwrap_or_else(|error| panic!("router must respond: {error}"));

        assert_eq!(response.status(), status, "{scope}");
    }
}

#[tokio::test]
async fn the_bearer_of_a_member_is_refused_before_clickhouse() {
    let mock = Mock::new();

    let response = app_as(&mock, false)
        .await
        .oneshot(with_bearer(post(record_body())))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        response.headers().get(CACHE_CONTROL),
        Some(&HeaderValue::from_static("no-store"))
    );
}

#[tokio::test]
async fn the_former_instance_token_header_admits_nothing() {
    let mock = Mock::new();
    let request = Request::builder()
        .method("POST")
        .uri("/v1/raw-data")
        .header("content-type", "application/json")
        .header("x-insight-token", "former-token-0123456789abcdefghijk")
        .body(record_body())
        .unwrap_or_else(|error| panic!("test request must be valid: {error}"));

    let response = app(&mock)
        .await
        .oneshot(request)
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_name_no_dataset_could_have_is_not_found_and_reaches_no_table() {
    let mock = Mock::new();

    let response = app(&mock)
        .await
        .oneshot(with_bearer(post(Body::from(
            r#"{"dataset":"   ","raw_data":null}"#,
        ))))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn oversized_request_is_rejected_before_an_insert() {
    let mock = Mock::new();
    let body = format!(
        r#"{{"dataset":"synthetic_events","raw_data":"{}"}}"#,
        "x".repeat(MAX_REQUEST_BODY_BYTES)
    );

    let response = app(&mock)
        .await
        .oneshot(with_bearer(post(Body::from(body))))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn a_saturated_gate_refuses_a_bearer_before_asking_identity() {
    let mock = Mock::new();
    let datasets = a_ready_dataset(mock.url(), "ds_synthetic_events_1").await;
    let admission = IngestAdmission::new();
    let _permits: Vec<_> = (0..MAX_CONCURRENT_WRITES)
        .map(|_| {
            admission
                .write_slots
                .clone()
                .try_acquire_owned()
                .unwrap_or_else(|error| panic!("test must saturate the gate: {error}"))
        })
        .collect();
    let openapi = OpenApiRegistryImpl::new();
    let app = register_routes(
        Router::new(),
        &openapi,
        state_as(&mock, datasets, false),
        admission,
    );

    let response = app
        .oneshot(with_bearer(post(unpollable_body())))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(
        response.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "a member's bearer would get 403 if identity were asked first"
    );
}

#[tokio::test]
async fn saturated_gate_rejects_without_polling_the_body_or_clickhouse() {
    let mock = Mock::new();
    let state = state(
        &mock,
        a_ready_dataset(mock.url(), "ds_synthetic_events_1").await,
    );
    let admission = IngestAdmission::new();
    let _permits: Vec<_> = (0..MAX_CONCURRENT_WRITES)
        .map(|_| {
            admission
                .write_slots
                .clone()
                .try_acquire_owned()
                .unwrap_or_else(|error| panic!("test must saturate the gate: {error}"))
        })
        .collect();
    let openapi = OpenApiRegistryImpl::new();
    let app = register_routes(Router::new(), &openapi, state, admission);

    let unauthorized = app
        .clone()
        .oneshot(post(unpollable_body()))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));
    let saturated = app
        .oneshot(with_bearer(post(unpollable_body())))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(saturated.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        saturated.headers().get(CACHE_CONTROL),
        Some(&HeaderValue::from_static("no-store"))
    );
}

#[tokio::test]
async fn missing_json_content_type_remains_unsupported_media_type() {
    let mock = Mock::new();
    let request = Request::builder()
        .method("POST")
        .uri("/v1/raw-data")
        .header(axum::http::header::AUTHORIZATION, "Bearer synthetic-token")
        .body(Body::from(r#"{"dataset":"synthetic_events","raw_data":1}"#))
        .unwrap_or_else(|error| panic!("test request must be valid: {error}"));

    let response = app(&mock)
        .await
        .oneshot(request)
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test]
async fn clickhouse_failure_returns_only_a_generic_error() {
    let mock = Mock::new();
    mock.add(handlers::failure(status::INTERNAL_SERVER_ERROR));

    let response = app(&mock)
        .await
        .oneshot(with_bearer(post(Body::from(
            r#"{"dataset":"synthetic_events","raw_data":1}"#,
        ))))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));
    let status = response.status();
    let body = to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap_or_else(|error| panic!("response body must be readable: {error}"));
    let body = String::from_utf8_lossy(&body);

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!body.contains("ClickHouse"));
    assert!(!body.contains("database"));
}

#[tokio::test]
async fn openapi_documents_no_instance_token_and_the_timeout_response() {
    let mock = Mock::new();
    let openapi = OpenApiRegistryImpl::new();
    let state = state(
        &mock,
        a_ready_dataset(mock.url(), "ds_synthetic_events_1").await,
    );
    let _ = register_routes(Router::new(), &openapi, state, IngestAdmission::new());
    let document = openapi
        .build_openapi(&OpenApiInfo::default())
        .unwrap_or_else(|error| panic!("OpenAPI document must build: {error}"));
    let document = serde_json::to_value(document)
        .unwrap_or_else(|error| panic!("OpenAPI document must serialize: {error}"));
    let operation = &document["paths"]["/v1/raw-data"]["post"];
    let parameters = operation["parameters"]
        .as_array()
        .cloned()
        .unwrap_or_default();

    assert!(
        parameters
            .iter()
            .all(|parameter| parameter["name"] != "X-Insight-Token"),
        "the instance token header is gone: {parameters:?}"
    );
    assert!(operation["responses"].get("403").is_some());
    assert!(operation["responses"].get("504").is_some());
}

#[test]
fn a_store_that_did_not_answer_in_time_is_a_gateway_timeout() {
    let dataset =
        DefinitionId::parse("commits").unwrap_or_else(|error| panic!("the name parses: {error}"));

    let response = ingest_error(
        &dataset,
        IngestError::Table(crate::v3::store::dataset_tables::DatasetTableError::Timeout),
    )
    .into_response();

    assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
}

#[test]
fn a_record_named_for_a_dataset_that_is_not_ready_is_not_found() {
    let dataset =
        DefinitionId::parse("commits").unwrap_or_else(|error| panic!("the name parses: {error}"));

    let response = ingest_error(&dataset, IngestError::NotReady).into_response();

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
