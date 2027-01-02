use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use axum::http::header::WWW_AUTHENTICATE;
use serde_json::json;

use super::*;
use crate::resource::{ANALYTICS, V3};
use crate::test_support::{Issuer, TENANT};

#[tokio::test]
async fn a_token_issued_for_this_resource_names_its_holder_and_tenant() {
    let issuer = Issuer::start().await;
    let token = issuer.sign(&issuer.claims(V3));

    let Ok(grant) = issuer.verifier().verify(&token, "", V3).await else {
        panic!("a token for this resource is accepted");
    };

    assert_eq!(grant.tenant(), TENANT);
    assert_eq!(grant.subject_type(), SubjectType::User);
    assert!(grant.is_administrator());
    assert!(grant.holds("mcp:author"));
    issuer.stop();
}

#[tokio::test]
async fn a_token_serves_only_the_path_its_audience_names() {
    let issuer = Issuer::start().await;
    let cases = [(V3, ANALYTICS), (ANALYTICS, V3)];

    for (minted, asked) in cases {
        let token = issuer.sign(&issuer.claims(minted));

        let Err(failure) = issuer.verifier().verify(&token, "", asked).await else {
            panic!("a token for {} does not open {}", minted.path, asked.path);
        };
        assert!(matches!(failure, AuthFailure::Unauthorized), "{failure:?}");
    }

    issuer.stop();
}

#[tokio::test]
async fn a_token_for_a_service_rather_than_a_person_is_refused() {
    let issuer = Issuer::start().await;
    let mut claims = issuer.claims(V3);
    claims["sub_type"] = json!("service");
    let token = issuer.sign(&claims);

    let Err(failure) = issuer.verifier().verify(&token, "", V3).await else {
        panic!("an MCP grant belongs to a person, not a service");
    };

    assert!(
        matches!(failure, AuthFailure::InsufficientScope),
        "{failure:?}"
    );
    issuer.stop();
}

#[tokio::test]
async fn a_personal_api_token_acts_as_its_owner() {
    let issuer = Issuer::start().await;
    let mut claims = issuer.claims(V3);
    claims["sub_type"] = json!("api_token");
    let token = issuer.sign(&claims);

    let Ok(grant) = issuer.verifier().verify(&token, "", V3).await else {
        panic!("a personal API token is accepted");
    };

    assert_eq!(grant.subject_type(), SubjectType::ApiToken);
    issuer.stop();
}

#[tokio::test]
async fn a_token_without_a_real_tenant_is_refused() {
    let issuer = Issuer::start().await;

    for tenant in [
        Uuid::nil().to_string(),
        "not-a-tenant".to_owned(),
        String::new(),
    ] {
        let mut claims = issuer.claims(V3);
        claims["tenant_id"] = json!(tenant);
        let token = issuer.sign(&claims);

        let Err(failure) = issuer.verifier().verify(&token, "", V3).await else {
            panic!("should refuse tenant {tenant:?}");
        };
        assert!(
            matches!(failure, AuthFailure::Unauthorized),
            "{tenant:?}: {failure:?}"
        );
    }

    issuer.stop();
}

#[tokio::test]
async fn an_expired_token_is_refused() {
    let issuer = Issuer::start().await;
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        panic!("the clock is after the epoch");
    };
    let now = now.as_secs();
    let mut claims = issuer.claims(V3);
    claims["iat"] = json!(now - 1200);
    claims["exp"] = json!(now - 600);
    let token = issuer.sign(&claims);

    let Err(failure) = issuer.verifier().verify(&token, "", V3).await else {
        panic!("an expired token is not a credential");
    };

    assert!(matches!(failure, AuthFailure::Unauthorized), "{failure:?}");
    issuer.stop();
}

#[tokio::test]
async fn a_token_from_another_issuer_is_refused() {
    let issuer = Issuer::start().await;
    let mut claims = issuer.claims(V3);
    claims["iss"] = json!("https://elsewhere.example.invalid");
    let token = issuer.sign(&claims);

    let Err(failure) = issuer.verifier().verify(&token, "", V3).await else {
        panic!("only this gateway issues tokens this server accepts");
    };

    assert!(matches!(failure, AuthFailure::Unauthorized), "{failure:?}");
    issuer.stop();
}

#[tokio::test]
async fn a_token_that_is_not_a_token_at_all_is_refused() {
    let issuer = Issuer::start().await;

    let Err(failure) = issuer.verifier().verify("not-a-token", "", V3).await else {
        panic!("an unparseable bearer is not a credential");
    };

    assert!(matches!(failure, AuthFailure::Unauthorized), "{failure:?}");
    issuer.stop();
}

#[tokio::test]
async fn a_token_serves_only_the_host_its_audience_names() {
    let issuer = Issuer::start().await;
    let verifier = issuer.verifier();
    let mut claims = issuer.claims(V3);
    claims["aud"] = json!(verifier.audience_on("tenant-a.example", V3));
    let token = issuer.sign(&claims);
    let cases = [
        ("tenant-a.example", true),
        ("TENANT-A.example.", true),
        ("tenant-b.example", false),
        ("", false),
    ];

    for (host, accepted) in cases {
        assert_eq!(
            verifier.verify(&token, host, V3).await.is_ok(),
            accepted,
            "host {host:?}"
        );
    }

    issuer.stop();
}

#[test]
fn a_public_url_that_is_not_an_origin_this_server_can_trust_is_refused() {
    for raw in [
        "",
        "not-a-url",
        "ftp://insight.example.invalid",
        "https://insight.example.invalid/path",
        "https://insight.example.invalid/?query=1",
        "https://user:secret@insight.example.invalid",
        "http://insight.example.invalid",
        "http://10.0.0.1",
    ] {
        assert!(
            validate_public_url(raw, false).is_err(),
            "should reject: {raw:?}"
        );
    }
}

#[test]
fn an_https_origin_a_loopback_origin_and_an_allowed_private_origin_pass() {
    for (raw, allow_private) in [
        ("https://insight.example.invalid", false),
        ("http://localhost:3000", false),
        ("http://10.0.0.1", true),
    ] {
        assert!(
            validate_public_url(raw, allow_private).is_ok(),
            "should accept: {raw:?}"
        );
    }
}

#[test]
fn a_challenge_names_the_metadata_document_and_scope_of_its_path() {
    let Ok(verifier) = TokenVerifier::new("https://insight.example.invalid", "", false) else {
        panic!("a plain https origin is a valid public URL");
    };

    for resource in [ANALYTICS, V3] {
        let response = verifier.challenge(StatusCode::UNAUTHORIZED, "invalid_token", "", resource);

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let Some(header) = response
            .headers()
            .get(WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok())
        else {
            panic!("a challenge carries WWW-Authenticate");
        };
        assert!(
            header.contains(&format!(
                "insight.example.invalid/.well-known/oauth-protected-resource{}\"",
                resource.path
            )),
            "{header}"
        );
        assert!(
            header.contains(&format!("scope=\"{}\"", resource.scope)),
            "{header}"
        );
        assert!(header.contains("invalid_token"), "{header}");
    }
}

#[test]
fn the_keys_can_be_fetched_from_somewhere_the_advertised_origin_is_not() {
    let Ok(verifier) = TokenVerifier::new(
        "http://localhost:8080",
        "http://gateway:8080/.well-known/jwks.json",
        true,
    ) else {
        panic!("a private-network origin with its own keys URL builds");
    };

    assert_eq!(
        verifier.inner.jwks_url,
        "http://gateway:8080/.well-known/jwks.json"
    );
    assert_eq!(
        verifier.audience_on("", V3).as_deref(),
        Some("http://localhost:8080/mcp/v3")
    );
    assert_eq!(verifier.inner.issuer, "http://localhost:8080");
}

#[test]
fn without_its_own_keys_url_the_advertised_origin_serves_them() {
    let Ok(verifier) = TokenVerifier::new("https://insight.example.invalid", "", false) else {
        panic!("a public origin builds");
    };

    assert_eq!(
        verifier.inner.jwks_url,
        "https://insight.example.invalid/.well-known/jwks.json"
    );
}

#[test]
fn decode_errors_split_backend_outage_from_bad_tokens() {
    use jsonwebtoken::errors::{Error, ErrorKind};

    let outage = Error::from(ErrorKind::Provider("backend down".to_owned()));
    assert!(matches!(decode_failure(&outage), AuthFailure::Unavailable));

    for kind in [
        ErrorKind::InvalidSignature,
        ErrorKind::ExpiredSignature,
        ErrorKind::InvalidAlgorithm,
    ] {
        assert!(
            matches!(
                decode_failure(&Error::from(kind.clone())),
                AuthFailure::Unauthorized
            ),
            "{kind:?}"
        );
    }
}

#[test]
fn only_one_well_formed_bearer_header_yields_a_token() {
    let cases: [(&[&str], Option<&str>); 6] = [
        (&["Bearer abc"], Some("abc")),
        (&[], None),
        (&["Basic abc"], None),
        (&["Bearer "], None),
        (&["Bearer a b"], None),
        (&["Bearer abc", "Bearer def"], None),
    ];

    for (values, expected) in cases {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(AUTHORIZATION, HeaderValue::from_static(value));
        }

        assert_eq!(bearer_token(&headers), expected, "{values:?}");
    }
}

#[tokio::test]
async fn concurrent_jwks_misses_share_one_refresh() -> anyhow::Result<()> {
    let requests = Arc::new(AtomicUsize::new(0));
    let app = axum::Router::new().route(
        "/.well-known/jwks.json",
        axum::routing::get({
            let requests = Arc::clone(&requests);
            move || {
                let requests = Arc::clone(&requests);
                async move {
                    requests.fetch_add(1, Ordering::SeqCst);
                    axum::Json(json!({ "keys": [] }))
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let server = tokio::spawn(async move { axum::serve(listener, app).await });
    let verifier = TokenVerifier::new(&format!("http://{address}"), "", false)?;

    let (first, second) = tokio::join!(verifier.cached_jwks(), verifier.cached_jwks());

    assert!(first.is_ok());
    assert!(second.is_ok());
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert!(verifier.refresh_jwks(Some("missing-key")).await.is_ok());
    assert!(verifier.refresh_jwks(Some("missing-key")).await.is_ok());
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    server.abort();
    Ok(())
}
