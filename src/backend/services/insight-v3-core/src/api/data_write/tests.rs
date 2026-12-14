use axum::http::HeaderValue;
use axum::http::header::AUTHORIZATION;

use super::*;

fn bearer(authorization: &str) -> Bearer {
    let mut headers = HeaderMap::new();
    let Ok(value) = HeaderValue::from_str(authorization) else {
        panic!("the synthetic header is valid: {authorization}");
    };
    headers.insert(AUTHORIZATION, value);
    let Ok(bearer) = Bearer::forwarded(&headers) else {
        panic!("the header carries a bearer: {authorization}");
    };

    bearer
}

fn admitted(authorization: &str) -> AdmittedAdministrator {
    AdmittedAdministrator {
        person: PersonId::new(uuid::Uuid::nil()),
        bearer: bearer(authorization),
    }
}

fn refusal(reason: &'static str) -> CanonicalError {
    CanonicalError::internal(reason).create()
}

#[test]
fn the_claims_decide_between_a_grant_and_a_missing_scope() {
    let cases = [
        (synthetic_bearer("user", None), DataWrite::Granted),
        (
            synthetic_bearer("api_token", Some("v3:data-write")),
            DataWrite::Granted,
        ),
        (
            synthetic_bearer("api_token", Some("v3:api v3:mcp")),
            DataWrite::MissingScope,
        ),
        (synthetic_bearer("api_token", None), DataWrite::MissingScope),
    ];

    for (authorization, expected) in cases {
        assert_eq!(
            data_write(&bearer(&authorization)),
            expected,
            "{authorization}"
        );
    }
}

#[test]
fn a_bearer_whose_claims_cannot_be_read_is_not_a_missing_scope() {
    for authorization in [
        "Bearer synthetic-token",
        "Bearer a.!!.c",
        "Bearer a.e30.c",
        "Bearer a.b.c.d",
        "Basic e30",
    ] {
        assert_eq!(
            data_write(&bearer(authorization)),
            DataWrite::UnreadableClaims,
            "should name unreadable claims: {authorization}"
        );
    }
}

#[test]
fn each_refusal_names_its_own_cause() {
    let cases = [
        (
            synthetic_bearer("api_token", Some("v3:api")),
            DATA_WRITE_REQUIRED,
        ),
        ("Bearer synthetic-token".to_owned(), CLAIMS_UNREADABLE),
    ];

    for (authorization, reason) in cases {
        let Err(error) = require_data_write(&admitted(&authorization), refusal) else {
            panic!("should refuse: {authorization}");
        };
        let shown = format!("{error:?}");
        assert!(
            shown.contains(reason),
            "{authorization} should give {reason:?}, got {shown}"
        );
    }
}

#[test]
fn a_granted_write_returns_the_admitted_person() {
    let person = require_data_write(&admitted(&synthetic_bearer("user", None)), refusal);

    assert_eq!(person.ok(), Some(PersonId::new(uuid::Uuid::nil())));
}
