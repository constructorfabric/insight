use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::time::Instant;

use super::{OidcClient, REFRESH_METADATA_MAX_AGE_SECS, RefreshOutcome, build_http};
use crate::config::IdpConfig;

type R = Result<(), Box<dyn Error>>;

#[derive(Clone, Default)]
struct IdpCalls {
    discovery: Arc<AtomicUsize>,
    jwks: Arc<AtomicUsize>,
    token: Arc<AtomicUsize>,
    token_calls_left_to_fail: Arc<AtomicUsize>,
}

impl IdpCalls {
    fn counts(&self) -> (usize, usize, usize) {
        (
            self.discovery.load(Ordering::SeqCst),
            self.jwks.load(Ordering::SeqCst),
            self.token.load(Ordering::SeqCst),
        )
    }
}

#[derive(Clone)]
struct MockIdp {
    issuer: String,
    calls: IdpCalls,
}

async fn discovery(State(idp): State<MockIdp>) -> Json<Value> {
    idp.calls.discovery.fetch_add(1, Ordering::SeqCst);
    let issuer = &idp.issuer;
    Json(json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/auth"),
        "token_endpoint": format!("{issuer}/token"),
        "jwks_uri": format!("{issuer}/jwks"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
    }))
}

async fn jwks(State(idp): State<MockIdp>) -> Json<Value> {
    idp.calls.jwks.fetch_add(1, Ordering::SeqCst);
    Json(json!({ "keys": [] }))
}

async fn token(State(idp): State<MockIdp>) -> Response {
    idp.calls.token.fetch_add(1, Ordering::SeqCst);
    let fails = idp
        .calls
        .token_calls_left_to_fail
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
            left.checked_sub(1)
        })
        .is_ok();
    if fails {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    Json(json!({
        "access_token": "access",
        "token_type": "Bearer",
        "expires_in": 300,
        "refresh_token": "rotated",
    }))
    .into_response()
}

async fn client_of_mock_idp(
    failing_token_calls: usize,
) -> Result<(OidcClient, IdpCalls), Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let issuer = format!("http://{}", listener.local_addr()?);
    let calls = IdpCalls::default();
    calls
        .token_calls_left_to_fail
        .store(failing_token_calls, Ordering::SeqCst);
    let router = Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/jwks", get(jwks))
        .route("/token", post(token))
        .with_state(MockIdp {
            issuer: issuer.clone(),
            calls: calls.clone(),
        });
    tokio::spawn(async move { axum::serve(listener, router).await });

    let idp = IdpConfig {
        issuer_url: issuer,
        client_id: "insight".to_owned(),
        ..IdpConfig::default()
    };
    let client = OidcClient::flat(&idp, "https://portal.example/callback", build_http(&idp)?);
    Ok((client, calls))
}

async fn refresh(client: &OidcClient) -> RefreshOutcome {
    let send_by = Instant::now() + Duration::from_secs(60);
    client.refresh_grant("current", send_by).await
}

#[tokio::test]
async fn a_refresh_reuses_the_provider_metadata_an_earlier_refresh_discovered() -> R {
    let (client, calls) = client_of_mock_idp(0).await?;

    for attempt in 1..=2 {
        let outcome = refresh(&client).await;
        assert!(
            matches!(outcome, RefreshOutcome::Refreshed { .. }),
            "refresh {attempt}: {outcome:?}"
        );
    }

    assert_eq!(
        calls.counts(),
        (1, 1, 2),
        "(discovery, JWKS, token) calls for two refreshes"
    );
    Ok(())
}

#[tokio::test]
async fn a_refresh_rediscovers_once_the_cached_metadata_outlives_its_age() -> R {
    let (client, calls) = client_of_mock_idp(0).await?;

    let first = refresh(&client).await;
    let too_old = Instant::now()
        .checked_sub(Duration::from_secs(REFRESH_METADATA_MAX_AGE_SECS + 1))
        .ok_or("clock too close to its origin")?;
    client
        .cached_refresh_metadata()
        .as_mut()
        .ok_or("the first refresh should cache the metadata it discovered")?
        .discovered_at = too_old;
    let second = refresh(&client).await;

    assert!(
        matches!(first, RefreshOutcome::Refreshed { .. }),
        "first refresh: {first:?}"
    );
    assert!(
        matches!(second, RefreshOutcome::Refreshed { .. }),
        "second refresh: {second:?}"
    );
    assert_eq!(
        calls.counts(),
        (2, 2, 2),
        "(discovery, JWKS, token) calls when the cached metadata outlived its age"
    );
    Ok(())
}

#[tokio::test]
async fn a_failed_token_call_makes_the_next_refresh_rediscover() -> R {
    let (client, calls) = client_of_mock_idp(1).await?;

    let failed = refresh(&client).await;
    let retried = refresh(&client).await;

    assert!(
        matches!(failed, RefreshOutcome::Transient(_)),
        "first refresh: {failed:?}"
    );
    assert!(
        matches!(retried, RefreshOutcome::Refreshed { .. }),
        "second refresh: {retried:?}"
    );
    assert_eq!(
        calls.counts(),
        (2, 2, 2),
        "(discovery, JWKS, token) calls around a failed token call"
    );
    Ok(())
}

#[tokio::test]
async fn a_refresh_past_its_send_by_time_never_sends_the_token_request() -> R {
    let (client, calls) = client_of_mock_idp(0).await?;
    let already_passed = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .ok_or("clock too close to its origin")?;

    let late = client.refresh_grant("current", already_passed).await;
    let on_time = refresh(&client).await;

    assert!(
        matches!(late, RefreshOutcome::Transient(_)),
        "late refresh: {late:?}"
    );
    assert!(
        matches!(on_time, RefreshOutcome::Refreshed { .. }),
        "on-time refresh: {on_time:?}"
    );
    assert_eq!(
        calls.counts(),
        (1, 1, 1),
        "(discovery, JWKS, token) calls: the late refresh still caches the metadata it discovered"
    );
    Ok(())
}
