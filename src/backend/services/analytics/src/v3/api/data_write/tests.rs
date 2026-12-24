use axum::http::header::AUTHORIZATION;
use axum::http::{Extensions, HeaderMap, HeaderValue};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use toolkit_security::SecurityContext;

use super::*;
use crate::v3::domain::access::PersonId;

fn authenticated(ctx: SecurityContext, authorization: &str) -> Authenticated {
    let mut extensions = Extensions::new();
    extensions.insert(ctx);
    let mut headers = HeaderMap::new();
    let Ok(value) = HeaderValue::from_str(authorization) else {
        panic!("the synthetic header is valid: {authorization}");
    };
    headers.insert(AUTHORIZATION, value);

    Authenticated::from_parts(&extensions, &headers)
        .unwrap_or_else(|error| panic!("a verified context is admitted: {error:?}"))
}

fn admitted(auth: &Authenticated) -> AdmittedAdministrator<'_> {
    AdmittedAdministrator {
        caller: Caller::admin(PersonId::new(uuid::Uuid::nil())),
        auth,
    }
}

fn refusal(reason: &'static str) -> CanonicalError {
    CanonicalError::internal(reason).create()
}

fn unsigned_claims(sub_type: &str, scope: &str) -> String {
    let claims = serde_json::json!({ "sub_type": sub_type, "scope": scope });
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());

    format!("Bearer e30.{payload}.c2lnbmF0dXJl")
}

#[test]
fn the_verified_scopes_decide_between_a_grant_and_a_refusal() {
    let cases: [(&str, &[&str], bool); 6] = [
        ("user", &[], true),
        ("user", &["admin"], true),
        ("api_token", &["sql_api", "v3:data-write"], true),
        ("api_token", &["sql_api", "v3:api", "v3:mcp"], false),
        ("api_token", &["v3:data-writer"], false),
        ("api_token", &[], false),
    ];

    for (sub_type, scopes, granted) in cases {
        let auth = authenticated(
            crate::v3::api::verified(sub_type, scopes),
            "Bearer synthetic-token",
        );

        let answer = require_data_write(&admitted(&auth), refusal);

        assert_eq!(
            answer.is_ok(),
            granted,
            "sub_type={sub_type} scopes={scopes:?}"
        );
    }
}

#[test]
fn a_token_without_a_subject_type_may_not_write_data() {
    let untyped = SecurityContext::builder()
        .subject_id(crate::v3::api::TEST_SUBJECT)
        .subject_tenant_id(Authenticated::TEST_TENANT)
        .build()
        .unwrap_or_else(|error| panic!("the test context builds: {error}"));
    let auth = authenticated(untyped, "Bearer synthetic-token");

    let Err(error) = require_data_write(&admitted(&auth), refusal) else {
        panic!("a token without sub_type must not be taken for a session");
    };

    assert!(
        format!("{error:?}").contains(DATA_WRITE_REQUIRED),
        "{error:?}"
    );
}

#[test]
fn a_scope_written_only_in_the_unverified_token_body_grants_nothing() {
    let forged = unsigned_claims("user", "v3:data-write");
    let auth = authenticated(
        crate::v3::api::verified("api_token", &["sql_api", "v3:api"]),
        &forged,
    );

    let Err(error) = require_data_write(&admitted(&auth), refusal) else {
        panic!("the claims in the bearer are not verified and must not grant data write");
    };

    assert!(
        format!("{error:?}").contains(DATA_WRITE_REQUIRED),
        "{error:?}"
    );
}

#[test]
fn a_granted_write_returns_the_admitted_person() {
    let auth = authenticated(
        crate::v3::api::verified("user", &[]),
        "Bearer synthetic-token",
    );

    let caller = require_data_write(&admitted(&auth), refusal);

    assert_eq!(
        caller.ok().map(|caller| caller.person),
        Some(PersonId::new(uuid::Uuid::nil()))
    );
}
