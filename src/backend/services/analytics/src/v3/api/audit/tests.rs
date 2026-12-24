use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::request::Parts;
use axum::http::{Request, StatusCode};
use clickhouse::test::Mock;
use insight_audit::{Action, Category, Envelope, Record, SubjectType, Target};
use serde_json::json;
use tokio::sync::mpsc;
use toolkit::api::OpenApiRegistryImpl;
use toolkit_security::SecurityContext;
use tower::ServiceExt as _;
use uuid::Uuid;

use super::{Audit, SERVICE};
use crate::v3::api::AppState;
use crate::v3::chat::ChatClient;
use crate::v3::domain::access::{Caller, PersonId, TenantId};
use crate::v3::domain::query::metric_query::{People, Warehouse};
use crate::v3::store::definitions::memory::MemoryDefinitions;

mod routes;

type R = Result<(), Box<dyn std::error::Error>>;

const PERSON: Uuid = Uuid::from_u128(0x0192_a1b2_0000_7000_8000_0000_0000_0001);

fn tenant_b() -> TenantId {
    TenantId::new(Uuid::from_u128(0xb)).unwrap_or_else(|| panic!("not nil"))
}

struct Fixture {
    _clickhouse: Mock,
    state: Arc<AppState>,
    records: mpsc::Receiver<Record>,
}

fn fixture() -> Fixture {
    let mut mock = Mock::new();
    mock.non_exhaustive();
    let (emitter, records) = insight_audit::Emitter::recording(SERVICE);
    let state = AppState::new(
        Warehouse::for_tests(
            insight_clickhouse::Client::new(insight_clickhouse::Config::new(mock.url(), "insight")),
            People::new("identity"),
        ),
        Arc::new(MemoryDefinitions::new()),
        ChatClient::keyless(),
        crate::v3::store::identity::IdentityClient::fixed(true).with_administrators(&[PERSON]),
        crate::v3::api::Datasets::offline(mock.url()),
        crate::v3::store::catalog::Catalog::fixed(Vec::new()),
    )
    .with_audit(emitter);

    Fixture {
        _clickhouse: mock,
        state: Arc::new(state),
        records,
    }
}

fn drained(records: &mut mpsc::Receiver<Record>) -> Vec<Envelope> {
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

fn context_of(tenant: TenantId) -> SecurityContext {
    SecurityContext::builder()
        .subject_id(PERSON)
        .subject_type("user")
        .subject_tenant_id(tenant.uuid())
        .build()
        .unwrap_or_else(|error| panic!("the context builds: {error}"))
}

async fn create_folder(router: &Router, tenant: TenantId, name: &str) -> StatusCode {
    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/folders")
        .header("authorization", format!("Bearer {PERSON}"))
        .header("x-correlation-id", "request-1")
        .header("content-type", "application/json")
        .body(Body::from(json!({ "name": name }).to_string()))
        .unwrap_or_else(|error| panic!("the request builds: {error}"));
    request.extensions_mut().insert(context_of(tenant));

    router
        .clone()
        .oneshot(request)
        .await
        .unwrap_or_else(|error| panic!("the router answers: {error}"))
        .status()
}

#[tokio::test]
async fn a_write_is_audited_in_the_tenant_of_the_caller() -> R {
    let mut fixture = fixture();
    let router = crate::v3::api::folders::register_routes(
        Router::new(),
        &OpenApiRegistryImpl::new(),
        &fixture.state,
    );

    assert_eq!(
        create_folder(&router, tenant_b(), "Team").await,
        StatusCode::CREATED
    );
    assert_eq!(
        create_folder(&router, TenantId::TEST, "Team").await,
        StatusCode::CREATED
    );

    let seen = drained(&mut fixture.records);
    let tenants: Vec<Uuid> = seen.iter().map(|event| event.tenant_id.into()).collect();
    assert_eq!(tenants, [tenant_b().uuid(), TenantId::TEST.uuid()]);
    let first = &seen[0];
    assert_eq!(first.action, Action::FolderCreated);
    assert_eq!(first.category, Category::Content);
    assert_eq!(first.service, SERVICE);
    assert_eq!(first.actor.subject_type, SubjectType::Person);
    assert_eq!(first.actor.id, PERSON.to_string());
    assert_eq!(first.target.target_type, "folder");
    assert_eq!(first.request_id, "request-1");
    assert_eq!(first.details["name"], "Team");
    Ok(())
}

#[tokio::test]
async fn a_refused_write_is_not_audited() {
    let mut fixture = fixture();
    let router = crate::v3::api::folders::register_routes(
        Router::new(),
        &OpenApiRegistryImpl::new(),
        &fixture.state,
    );

    let status = create_folder(&router, tenant_b(), "").await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(drained(&mut fixture.records).is_empty());
}

fn mcp_request(correlation: Option<&str>) -> Parts {
    let mut request = Request::builder();
    if let Some(id) = correlation {
        request = request.header("x-correlation-id", id);
    }
    let (parts, ()) = request
        .body(())
        .unwrap_or_else(|error| panic!("the request builds: {error}"))
        .into_parts();
    parts
}

#[tokio::test]
async fn an_mcp_write_is_audited_as_its_person_in_its_tenant_under_its_request() {
    let mut fixture = fixture();
    let caller = Caller::administrator(PersonId::new(PERSON), tenant_b());

    Audit::of_mcp(&fixture.state, &mcp_request(Some("request-1")), caller).emit(
        Action::DatasetSaved,
        Target::new(super::DATASET, "commits"),
        json!({}),
    );

    let seen = drained(&mut fixture.records);
    assert_eq!(seen.len(), 1);
    assert_eq!(Uuid::from(seen[0].tenant_id), tenant_b().uuid());
    assert_eq!(seen[0].actor.subject_type, SubjectType::Person);
    assert_eq!(seen[0].actor.id, PERSON.to_string());
    assert_eq!(seen[0].request_id, "request-1");
}

#[tokio::test]
async fn an_mcp_write_without_a_correlation_id_uses_its_event_id() {
    let mut fixture = fixture();
    let caller = Caller::administrator(PersonId::new(PERSON), tenant_b());

    Audit::of_mcp(&fixture.state, &mcp_request(None), caller).emit(
        Action::DatasetSaved,
        Target::new(super::DATASET, "commits"),
        json!({}),
    );

    let seen = drained(&mut fixture.records);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].request_id, seen[0].event_id.to_string());
}
