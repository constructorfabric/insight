use std::sync::Arc;

use axum::http::header::AUTHORIZATION;
use axum::http::{Extensions, HeaderMap, HeaderValue};
use toolkit_canonical_errors::{CanonicalError, resource_error};
use toolkit_security::SecurityContext;
use uuid::Uuid;

use super::{AppState, Authenticated, caller, verified, verified_as};
use crate::v3::chat::ChatClient;
use crate::v3::domain::query::metric_query::{People, Warehouse};
use crate::v3::store::definitions::memory::MemoryDefinitions;
use crate::v3::store::identity::IdentityClient;

const PERSON: Uuid = Uuid::from_u128(0xa);
const OTHER: Uuid = Uuid::from_u128(0xb);

fn state(identity: IdentityClient) -> Arc<AppState> {
    let url = "http://clickhouse.invalid";

    Arc::new(AppState::new(
        Warehouse::for_tests(
            insight_clickhouse::Client::new(insight_clickhouse::Config::new(url, "insight")),
            People::new("identity"),
        ),
        Arc::new(MemoryDefinitions::new()),
        ChatClient::keyless(),
        identity,
        crate::v3::api::Datasets::offline(url),
        crate::v3::store::catalog::Catalog::fixed(Vec::new()),
    ))
}

fn parts(ctx: SecurityContext, bearer_of: Uuid) -> (Extensions, HeaderMap) {
    let mut extensions = Extensions::new();
    extensions.insert(ctx);
    let mut headers = HeaderMap::new();
    let value = HeaderValue::from_str(&format!("Bearer {bearer_of}"))
        .unwrap_or_else(|error| panic!("the synthetic header is valid: {error}"));
    headers.insert(AUTHORIZATION, value);

    (extensions, headers)
}

#[resource_error("gts.cf.insight.insight_v3_core.authenticated_tests.v1~")]
struct TestError;

fn denied() -> CanonicalError {
    TestError::permission_denied()
        .with_reason(super::UNIDENTIFIED)
        .create()
}

#[test]
fn an_anonymous_context_is_unauthenticated() {
    let (extensions, headers) = parts(SecurityContext::anonymous(), PERSON);

    let Err(error) = Authenticated::from_parts(&extensions, &headers) else {
        panic!("an anonymous context must not pass as an authenticated caller");
    };

    assert_eq!(error.status_code(), 401, "{error:?}");
}

#[tokio::test]
async fn the_caller_is_the_verified_subject_with_the_role_identity_gives() {
    let (extensions, headers) = parts(verified_as(PERSON, "user", &[]), PERSON);
    let auth = Authenticated::from_parts(&extensions, &headers)
        .unwrap_or_else(|error| panic!("a verified context is admitted: {error:?}"));

    let found = caller(&state(IdentityClient::admin(PERSON)), &auth, denied)
        .await
        .unwrap_or_else(|error| panic!("the verified caller is identified: {error:?}"));

    assert_eq!(found.person.uuid(), PERSON);
    assert!(found.is_administrator());
}

#[tokio::test]
async fn identity_naming_another_person_than_the_token_is_refused() {
    let (extensions, headers) = parts(verified_as(PERSON, "user", &[]), OTHER);
    let auth = Authenticated::from_parts(&extensions, &headers)
        .unwrap_or_else(|error| panic!("a verified context is admitted: {error:?}"));

    let Err(error) = caller(&state(IdentityClient::admin(OTHER)), &auth, denied).await else {
        panic!("a caller whose identity differs from the token subject must be refused");
    };

    assert_eq!(error.status_code(), 403, "{error:?}");
}

#[test]
fn every_context_a_router_test_injects_names_a_tenant() {
    assert!(!verified("user", &[]).is_anonymous());
}
