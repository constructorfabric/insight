use axum::body::{Body, to_bytes};
use axum::http::Request;
use clickhouse::test::{Mock, handlers};
use serde::Serialize;
use serde_json::{Value, json};
use tower::ServiceExt as _;
use uuid::Uuid;

use super::super::tests::{
    CapturedRawDataRow, a_ready_dataset_in, app, audited, collected, of_tenant, with_bearer,
    with_context, with_datasets,
};
use super::*;
use crate::v3::domain::access::TenantId;

const TENANT_A: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00a1);
const TENANT_B: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00b2);

#[derive(Debug, Serialize, clickhouse::Row)]
struct StoredId {
    #[serde(with = "clickhouse::serde::uuid")]
    id: Uuid,
}

fn post(content_type: &str, body: impl Into<Body>) -> Request<Body> {
    post_to(
        "/v1/raw-data/batch?dataset=synthetic_events",
        content_type,
        body,
    )
}

fn post_to(uri: &str, content_type: &str, body: impl Into<Body>) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", content_type)
        .body(body.into())
        .unwrap_or_else(|error| panic!("test request must be valid: {error}"))
}

fn records(keys: &[&str]) -> String {
    let records: Vec<Value> = keys
        .iter()
        .map(|key| json!({ "key": key, "raw_data": { "key": key } }))
        .collect();
    Value::Array(records).to_string()
}

fn id_of(key: &str) -> Uuid {
    let dataset = DefinitionId::parse("synthetic_events")
        .unwrap_or_else(|error| panic!("the name parses: {error}"));
    crate::v3::domain::dataset_ingest::RecordKey::parse(key)
        .unwrap_or_else(|| panic!("the key parses"))
        .id_in(&dataset)
}

async fn answer(response: axum::response::Response) -> Value {
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap_or_else(|error| panic!("the body reads: {error}"));
    serde_json::from_slice(&bytes).unwrap_or_else(|error| panic!("the body is JSON: {error}"))
}

#[tokio::test]
async fn a_batch_of_many_records_lands_as_one_insert() {
    let keys: Vec<String> = (0..250).map(|index| format!("event-{index}")).collect();
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let mock = Mock::new();
    mock.add(handlers::provide(Vec::<StoredId>::new()));
    let recording = mock.add(handlers::record::<CapturedRawDataRow>());

    let response = app(&mock)
        .await
        .oneshot(with_bearer(post("application/json", records(&keys))))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));
    let status = response.status();
    let answered = answer(response).await;
    let rows = collected(recording).await;

    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(
        answered,
        json!({ "received": 250, "stored": 250, "duplicates": 0 })
    );
    assert_eq!(rows.len(), 250, "every record is a row of the one insert");
    assert!(
        rows.iter()
            .all(|row| row.received_at == rows[0].received_at)
    );
    assert_eq!(rows[7].id, id_of("event-7"));
    assert_eq!(rows[7].raw_data, r#"{"key":"event-7"}"#);
}

#[tokio::test]
async fn records_the_dataset_holds_already_are_not_stored_again() {
    let mock = Mock::new();
    mock.add(handlers::provide(vec![StoredId { id: id_of("b") }]));
    let recording = mock.add(handlers::record::<CapturedRawDataRow>());

    let response = app(&mock)
        .await
        .oneshot(with_bearer(post(
            "application/json",
            records(&["a", "b", "c"]),
        )))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));
    let answered = answer(response).await;
    let rows = collected(recording).await;

    assert_eq!(
        answered,
        json!({ "received": 3, "stored": 2, "duplicates": 1 })
    );
    let ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
    assert_eq!(ids, [id_of("a"), id_of("c")]);
}

#[tokio::test]
async fn a_batch_the_dataset_holds_whole_sends_no_insert() {
    let mock = Mock::new();
    mock.add(handlers::provide(vec![
        StoredId { id: id_of("a") },
        StoredId { id: id_of("b") },
    ]));

    let response = app(&mock)
        .await
        .oneshot(with_bearer(post("application/json", records(&["a", "b"]))))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(
        answer(response).await,
        json!({ "received": 2, "stored": 0, "duplicates": 2 })
    );
}

#[tokio::test]
async fn ndjson_lands_like_a_json_array() {
    let mock = Mock::new();
    mock.add(handlers::provide(Vec::<StoredId>::new()));
    let recording = mock.add(handlers::record::<CapturedRawDataRow>());
    let body = "{\"key\":\"a\",\"raw_data\":1}\n{\"key\":\"b\",\"raw_data\":2}\n";

    let response = app(&mock)
        .await
        .oneshot(with_bearer(post("application/x-ndjson", body)))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));
    let status = response.status();
    let rows = collected(recording).await;

    assert_eq!(status, StatusCode::OK);
    let bodies: Vec<&str> = rows.iter().map(|row| row.raw_data.as_str()).collect();
    assert_eq!(bodies, ["1", "2"]);
}

#[tokio::test]
async fn each_tenant_stores_its_records_under_its_own_tenant_with_the_same_keys() {
    for tenant in [TENANT_A, TENANT_B] {
        let mock = Mock::new();
        mock.add(handlers::provide(Vec::<StoredId>::new()));
        let recording = mock.add(handlers::record::<CapturedRawDataRow>());
        let held = TenantId::new(tenant).unwrap_or_else(|| panic!("{tenant} is not nil"));
        let datasets = a_ready_dataset_in(mock.url(), "ds_synthetic_events_1", &[held]).await;
        let body = json!([{ "key": "a", "raw_data": { "insight_tenant_id": TENANT_B } }]);

        let response = with_datasets(&mock, datasets)
            .oneshot(with_context(
                post("application/json", body.to_string()),
                of_tenant(tenant),
            ))
            .await
            .unwrap_or_else(|error| panic!("router must respond: {error}"));
        let status = response.status();
        let rows = collected(recording).await;

        assert_eq!(status, StatusCode::OK, "{tenant}");
        let [row] = rows.as_slice() else {
            panic!("one row for {tenant}, got {rows:?}");
        };
        assert_eq!(row.insight_tenant_id, tenant, "the row of {tenant}");
    }
}

#[tokio::test]
async fn a_batch_is_audited_once_in_the_tenant_of_the_caller() {
    let mock = Mock::new();
    mock.add(handlers::provide(vec![StoredId { id: id_of("b") }]));
    let _recording = mock.add(handlers::record::<CapturedRawDataRow>());
    let held = TenantId::new(TENANT_B).unwrap_or_else(|| panic!("not nil"));
    let datasets = a_ready_dataset_in(mock.url(), "ds_synthetic_events_1", &[held]).await;
    let (router, mut events) = audited(&mock, datasets);

    let response = router
        .oneshot(with_context(
            post("application/json", records(&["a", "b"])),
            of_tenant(TENANT_B),
        ))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(response.status(), StatusCode::OK);
    let mut seen = Vec::new();
    while let Ok(record) = events.try_recv() {
        seen.push(
            record
                .envelope()
                .unwrap_or_else(|error| panic!("a record holds an envelope: {error}")),
        );
    }
    assert_eq!(seen.len(), 1, "one batch is one event: {seen:?}");
    let event = &seen[0];
    assert_eq!(event.action, Action::DatasetRecordsIngested);
    assert_eq!(Uuid::from(event.tenant_id), TENANT_B);
    assert_eq!(event.target.target_type, "dataset");
    assert_eq!(event.target.id, "synthetic_events");
    assert_eq!(event.details, json!({ "received": 2, "stored": 1 }));
}

#[tokio::test]
async fn a_refused_batch_is_not_audited() {
    let mock = Mock::new();
    let datasets = a_ready_dataset_in(mock.url(), "ds_synthetic_events_1", &[]).await;
    let (router, mut events) = audited(&mock, datasets);

    let response = router
        .oneshot(with_bearer(post("application/json", "[]")))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_ne!(response.status(), StatusCode::OK);
    assert!(events.try_recv().is_err(), "a refusal emits nothing");
}

#[tokio::test]
async fn a_dataset_of_another_tenant_takes_no_records() {
    let mock = Mock::new();
    let held = TenantId::new(TENANT_A).unwrap_or_else(|| panic!("the tenant is not nil"));
    let datasets = a_ready_dataset_in(mock.url(), "ds_synthetic_events_1", &[held]).await;

    let response = with_datasets(&mock, datasets)
        .oneshot(with_context(
            post("application/json", records(&["a"])),
            of_tenant(TENANT_B),
        ))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_bad_request_is_refused_whole_before_clickhouse() {
    let too_many: Vec<String> = (0..=MAX_BATCH_RECORDS)
        .map(|index| format!("k{index}"))
        .collect();
    let too_many: Vec<&str> = too_many.iter().map(String::as_str).collect();
    let cases = [
        (
            post("text/plain", records(&["a"])),
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
        (
            post_to("/v1/raw-data/batch", "application/json", records(&["a"])),
            StatusCode::BAD_REQUEST,
        ),
        (post("application/json", "[]"), StatusCode::BAD_REQUEST),
        (
            post("application/json", records(&["a", "a"])),
            StatusCode::BAD_REQUEST,
        ),
        (
            post("application/json", records(&too_many)),
            StatusCode::BAD_REQUEST,
        ),
        (
            post(
                "application/json",
                r#"[{"key":"a","raw_data":1,"insight_tenant_id":"x"}]"#,
            ),
            StatusCode::BAD_REQUEST,
        ),
        (
            post("application/x-ndjson", "{\"key\":\"a\"}\n"),
            StatusCode::BAD_REQUEST,
        ),
        (
            post("application/json", vec![b' '; MAX_BATCH_BODY_BYTES + 1]),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
    ];

    for (request, status) in cases {
        let mock = Mock::new();
        let described = format!("{} {:?}", request.uri(), request.headers());

        let response = app(&mock)
            .await
            .oneshot(with_bearer(request))
            .await
            .unwrap_or_else(|error| panic!("router must respond: {error}"));

        assert_eq!(response.status(), status, "{described}");
    }
}

#[tokio::test]
async fn a_batch_needs_a_token_before_anything_else() {
    let mock = Mock::new();

    let response = app(&mock)
        .await
        .oneshot(post("application/json", records(&["a"])))
        .await
        .unwrap_or_else(|error| panic!("router must respond: {error}"));

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_read_only_replica_answers_503_with_a_retry_after_of_one_second() {
    use axum::response::IntoResponse as _;

    let dataset = DefinitionId::parse("synthetic_events")
        .unwrap_or_else(|error| panic!("the name parses: {error}"));
    let error = crate::v3::domain::dataset_ingest::IngestError::Table(
        crate::v3::store::dataset_tables::DatasetTableError::ReadOnly,
    );

    let response = super::super::ingest_error(&dataset, error).into_response();

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok()),
        Some("1")
    );
    let problem = answer(response).await;
    assert!(
        problem["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("again in 1 s")),
        "{problem}"
    );
}
