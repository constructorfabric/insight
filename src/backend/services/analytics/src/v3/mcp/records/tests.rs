use std::error::Error;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use axum::http::{HeaderValue, Request, StatusCode};
use chrono::{DateTime, Utc};
use clickhouse::test::{Mock, handlers};
use insight_mcp::test_support::Issuer;
use serde::{Deserialize, Serialize};
use tower::ServiceExt as _;
use uuid::Uuid;

use super::*;
use crate::v3::api::AppState;
use crate::v3::chat::ChatClient;
use crate::v3::domain::access::{Caller, PersonId};
use crate::v3::domain::query::metric_query::{People, Warehouse};
use crate::v3::store::definitions::memory::MemoryDefinitions;
use crate::v3::store::identity::IdentityClient;

type R = Result<(), Box<dyn Error>>;

#[derive(Debug, Serialize, clickhouse::Row)]
struct StoredId {
    #[serde(with = "clickhouse::serde::uuid")]
    id: Uuid,
}

#[derive(Debug, Deserialize, clickhouse::Row)]
struct Landed {
    #[serde(with = "clickhouse::serde::uuid")]
    insight_tenant_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    id: Uuid,
    table_name: String,
    raw_data: String,
    #[serde(with = "clickhouse::serde::chrono::datetime64::millis")]
    received_at: DateTime<Utc>,
}

fn surfaces(mock: &Mock) -> CustomSurfaces {
    CustomSurfaces::new(Arc::new(state(mock)))
}

fn audited(
    mock: &Mock,
) -> (
    CustomSurfaces,
    tokio::sync::mpsc::Receiver<insight_audit::Record>,
) {
    let (emitter, records) = insight_audit::Emitter::recording("insight-v3-core");
    let state = state(mock).with_audit(emitter);

    (CustomSurfaces::new(Arc::new(state)), records)
}

fn caller() -> Caller {
    Caller::administrator(PersonId::new(Uuid::from_u128(0xa)), TenantId::TEST)
}

fn correlated() -> Parts {
    let (parts, ()) = Request::builder()
        .header("x-correlation-id", "request-1")
        .body(())
        .unwrap_or_else(|error| panic!("the request builds: {error}"))
        .into_parts();
    parts
}

async fn put(surfaces: &CustomSurfaces, request: PutRecordsRequest) -> CallToolResult {
    put_records(
        &surfaces.view(TenantId::TEST),
        TenantId::TEST,
        surfaces.audit(&correlated(), caller()),
        request,
    )
    .await
}

fn state(mock: &Mock) -> AppState {
    let Ok(identity) = IdentityClient::new("http://identity.invalid") else {
        panic!("a plain http base URL builds an identity client");
    };
    AppState::new(
        Warehouse::for_tests(
            insight_clickhouse::Client::new(insight_clickhouse::Config::new(mock.url(), "insight")),
            People::new("identity"),
        ),
        Arc::new(MemoryDefinitions::new()),
        ChatClient::keyless(),
        identity,
        crate::v3::api::Datasets::holding(
            mock.url(),
            &[("commits", json!({ "title": "Commits", "fields": [] }))],
        ),
        crate::v3::store::catalog::Catalog::fixed(Vec::new()),
    )
}

fn request(keys: &[&str]) -> PutRecordsRequest {
    PutRecordsRequest {
        dataset: "commits".to_owned(),
        records: keys
            .iter()
            .map(|key| RecordRequest {
                key: (*key).to_owned(),
                raw_data: json!({ "key": key }),
            })
            .collect(),
    }
}

fn mcp_call(token: &str, arguments: &Value) -> Result<Request<Body>, Box<dyn Error>> {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "put_records", "arguments": arguments },
    });

    Ok(Request::builder()
        .method("POST")
        .uri(insight_mcp::V3.path)
        .header("host", "localhost")
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}"))?,
        )
        .body(Body::from(payload.to_string()))?)
}

async fn call_over_http(
    mock: &Mock,
    claims: impl FnOnce(&mut Value),
) -> Result<Value, Box<dyn Error>> {
    let issuer = Issuer::start().await;
    let router = super::super::router(&issuer, surfaces(mock));
    let mut signed = issuer.claims(insight_mcp::V3);
    signed["tenant_id"] = json!(TenantId::TEST.to_string());
    claims(&mut signed);
    let token = issuer.sign(&signed);

    let response = router
        .oneshot(mcp_call(
            &token,
            &json!({ "dataset": "commits", "records": [{ "key": "a", "raw_data": 1 }] }),
        )?)
        .await?;

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 64 * 1024).await?;
    issuer.stop();
    Ok(serde_json::from_slice(&body)?)
}

#[tokio::test]
async fn an_administrator_stores_records_over_http() -> R {
    let mock = Mock::new();
    mock.add(handlers::provide(Vec::<StoredId>::new()));
    let recording = mock.add(handlers::record::<Landed>());

    let answered = call_over_http(&mock, |_| {}).await?;
    let rows: Vec<Landed> = recording.collect().await;

    assert_ne!(answered["result"]["isError"], true, "{answered}");
    assert_eq!(
        answered["result"]["structuredContent"]["stored"], 1,
        "{answered}"
    );
    assert_eq!(rows.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_token_of_another_tenant_stores_nothing_in_the_dataset_of_this_one() -> R {
    let mock = Mock::new();
    let tenant_b = Uuid::from_u128(0x7e57_0000_0000_4000_8000_0000_0000_00b2);

    let answered = call_over_http(&mock, |claims| {
        claims["tenant_id"] = json!(tenant_b.to_string());
    })
    .await?;

    assert_eq!(answered["result"]["isError"], true, "{answered}");
    let said = answered["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(said.contains("no dataset named `commits`"), "{answered}");
    Ok(())
}

#[tokio::test]
async fn a_personal_token_without_the_data_write_scope_stores_nothing() -> R {
    let mock = Mock::new();

    let answered = call_over_http(&mock, |claims| {
        claims["sub_type"] = json!("api_token");
    })
    .await?;

    assert_eq!(answered["result"]["isError"], true, "{answered}");
    let said = answered["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(said.contains("v3:data-write"), "{answered}");
    Ok(())
}

#[tokio::test]
async fn records_land_in_the_tenant_of_the_server_as_one_insert() -> R {
    let mock = Mock::new();
    mock.add(handlers::provide(Vec::<StoredId>::new()));
    let recording = mock.add(handlers::record::<Landed>());
    let surfaces = surfaces(&mock);

    let answered = put(&surfaces, request(&["a", "b"])).await;
    let rows: Vec<Landed> = recording.collect().await;

    assert_ne!(answered.is_error, Some(true), "{answered:?}");
    assert_eq!(rows.len(), 2);
    for row in &rows {
        assert_eq!(row.insight_tenant_id, TenantId::TEST.uuid(), "{row:?}");
        assert_eq!(row.table_name, "commits");
        assert_eq!(row.received_at, rows[0].received_at);
    }
    assert_ne!(rows[0].id, rows[1].id);
    assert_eq!(rows[0].raw_data, r#"{"key":"a"}"#);
    Ok(())
}

#[tokio::test]
async fn stored_records_are_audited_once_as_the_caller_in_the_tenant() {
    let mock = Mock::new();
    mock.add(handlers::provide(Vec::<StoredId>::new()));
    let _recording = mock.add(handlers::record::<Landed>());
    let (surfaces, mut records) = audited(&mock);

    let answered = put(&surfaces, request(&["a", "b"])).await;

    assert_ne!(answered.is_error, Some(true), "{answered:?}");
    let seen = drained(&mut records);
    assert_eq!(seen.len(), 1, "one call is one event: {seen:?}");
    let event = &seen[0];
    assert_eq!(event.action, insight_audit::Action::DatasetRecordsIngested);
    assert_eq!(Uuid::from(event.tenant_id), TenantId::TEST.uuid());
    assert_eq!(event.actor.id, caller().person.to_string());
    assert_eq!(event.request_id, "request-1");
    assert_eq!(event.target.target_type, "dataset");
    assert_eq!(event.target.id, "commits");
    assert_eq!(event.details, json!({ "received": 2, "stored": 2 }));
}

#[tokio::test]
async fn refused_records_are_not_audited() {
    let mock = Mock::new();
    let (surfaces, mut records) = audited(&mock);
    let mut asked = request(&["a"]);
    asked.dataset = "refunds".to_owned();

    let answered = put(&surfaces, asked).await;

    assert_eq!(answered.is_error, Some(true), "{answered:?}");
    assert!(drained(&mut records).is_empty());
}

fn drained(
    records: &mut tokio::sync::mpsc::Receiver<insight_audit::Record>,
) -> Vec<insight_audit::Envelope> {
    let mut seen = Vec::new();
    while let Ok(record) = records.try_recv() {
        seen.push(
            record
                .envelope()
                .unwrap_or_else(|error| panic!("a record holds an envelope: {error}")),
        );
    }
    seen
}

#[tokio::test]
async fn a_call_over_the_tool_limit_is_refused_before_clickhouse() {
    let mock = Mock::new();
    let surfaces = surfaces(&mock);
    let keys: Vec<String> = (0..=MAX_TOOL_RECORDS)
        .map(|index| format!("k{index}"))
        .collect();
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();

    let answered = put(&surfaces, request(&keys)).await;

    assert_eq!(answered.is_error, Some(true), "{answered:?}");
}

#[tokio::test]
async fn a_dataset_nobody_declared_takes_no_records() {
    let mock = Mock::new();
    let surfaces = surfaces(&mock);
    let mut asked = request(&["a"]);
    asked.dataset = "refunds".to_owned();

    let answered = put(&surfaces, asked).await;

    assert_eq!(answered.is_error, Some(true), "{answered:?}");
}

#[test]
fn a_read_only_replica_asks_the_caller_to_send_the_call_again() {
    let dataset = DefinitionId::parse("commits").unwrap_or_else(|error| panic!("{error}"));
    let error = IngestError::Table(crate::v3::store::dataset_tables::DatasetTableError::ReadOnly);

    let answered = ingest_refusal(&dataset, error);

    assert_eq!(answered.is_error, Some(true));
    let said = serde_json::to_string(&answered.content).unwrap_or_default();
    assert!(said.contains("again in 1 s"), "{said}");
}
