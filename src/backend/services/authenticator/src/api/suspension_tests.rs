use std::error::Error;
use std::sync::Arc;

use axum::Extension;
use axum::extract::Query;
use axum::http::header::{HOST, LOCATION};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
use axum_extra::extract::cookie::{Cookie, CookieJar};
use secrecy::SecretString;
use uuid::Uuid;

use super::handlers::{authz, csrf, login, me, refresh};
use crate::api::AppState;
use crate::api::test_support::{seed_session, seed_session_with_jwt, state};
use crate::config::{AuthenticatorConfig, HostIdpConfig};
use crate::cookie::COOKIE_NAME;
use crate::mcp_oauth::types::RefreshGrant;

type R = Result<(), Box<dyn Error>>;

const HOST_A: &str = "tenant-a.example";
const HOST_B: &str = "tenant-b.example";

fn host(tenant: Uuid, name: &str, suspended: bool) -> HostIdpConfig {
    HostIdpConfig {
        issuer_url: format!("https://{name}/kc/realms/{name}"),
        client_id: "insight-authenticator".to_owned(),
        client_secret: Some(SecretString::from("synthetic-secret")),
        redirect_uri: Some(format!("https://{name}/auth/callback")),
        tenant_id: Some(tenant),
        suspended,
        ..HostIdpConfig::default()
    }
}

/// Tenant A suspended, tenant B active; fresh UUIDs keep runs apart on one Redis.
fn two_tenants() -> (AuthenticatorConfig, Uuid, Uuid) {
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
    let mut cfg = AuthenticatorConfig::default();
    cfg.idp
        .hosts
        .insert(HOST_A.to_owned(), host(a, HOST_A, true));
    cfg.idp
        .hosts
        .insert(HOST_B.to_owned(), host(b, HOST_B, false));
    (cfg, a, b)
}

fn on(host: &'static str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(HOST, HeaderValue::from_static(host));
    headers.insert("x-gateway-host", HeaderValue::from_static(host));
    headers
}

fn jar(token: &str) -> CookieJar {
    CookieJar::new().add(Cookie::new(COOKIE_NAME, token.to_owned()))
}

async fn seeded(
    state: &AppState,
    tenant: Uuid,
    issuer_host: &str,
) -> Result<(String, String), Box<dyn Error>> {
    let now = u64::try_from(chrono::Utc::now().timestamp())?;
    let jwt = state.keystore.sign(&crate::jwt::GatewayClaims {
        sub: Uuid::now_v7().to_string(),
        tenant_id: tenant,
        roles: vec![],
        sub_type: "user".to_owned(),
        sid: Uuid::now_v7().to_string(),
        iss: "https://gw.example".to_owned(),
        aud: "insight".to_owned(),
        scope: None,
        act: None,
        iat: now,
        exp: now + 300,
        jti: Uuid::now_v7().to_string(),
    })?;
    let session = seed_session_with_jwt(
        &state.sessions,
        tenant,
        Uuid::now_v7(),
        &format!("https://{issuer_host}/kc/realms/{issuer_host}"),
        "sub",
        &jwt,
    )
    .await?;
    Ok((session.session_id, session.token))
}

#[tokio::test]
#[ignore = "requires E2E_REDIS_URL pointing at a Redis (run-e2e.sh)"]
async fn a_suspended_tenant_session_is_refused_on_every_path_and_the_other_tenant_works() -> R {
    let (cfg, a, b) = two_tenants();
    let state = state(cfg).await?;

    for check in ["authz", "me", "csrf", "refresh"] {
        let (in_a, token_a) = seeded(&state, a, HOST_A).await?;
        let (in_b, token_b) = seeded(&state, b, HOST_B).await?;
        let (status_a, status_b) = match check {
            "authz" => (
                authz(Extension(state.clone()), jar(&token_a), on(HOST_A))
                    .await
                    .status(),
                authz(Extension(state.clone()), jar(&token_b), on(HOST_B))
                    .await
                    .status(),
            ),
            "me" => (
                me(Extension(state.clone()), jar(&token_a), on(HOST_A))
                    .await
                    .status(),
                me(Extension(state.clone()), jar(&token_b), on(HOST_B))
                    .await
                    .status(),
            ),
            "csrf" => (
                csrf(Extension(state.clone()), jar(&token_a), on(HOST_A))
                    .await
                    .status(),
                csrf(Extension(state.clone()), jar(&token_b), on(HOST_B))
                    .await
                    .status(),
            ),
            _ => (
                refresh(Extension(state.clone()), jar(&token_a), on(HOST_A))
                    .await
                    .status(),
                refresh(Extension(state.clone()), jar(&token_b), on(HOST_B))
                    .await
                    .status(),
            ),
        };
        assert_eq!(
            status_a,
            StatusCode::UNAUTHORIZED,
            "{check}: tenant A is suspended"
        );
        assert!(
            state.sessions.load_session(&in_a).await?.is_none(),
            "{check}: the refused session of tenant A is revoked"
        );
        assert_eq!(
            status_b,
            StatusCode::OK,
            "{check}: tenant B works as before"
        );
        assert!(
            state.sessions.load_session(&in_b).await?.is_some(),
            "{check}"
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires E2E_REDIS_URL pointing at a Redis (run-e2e.sh)"]
async fn sign_in_on_the_host_of_a_suspended_tenant_never_reaches_its_idp() -> R {
    let (cfg, _, _) = two_tenants();
    let state = state(cfg).await?;
    let query = Query::try_from_uri(&Uri::from_static("/auth/login"))?;

    let mut headers = HeaderMap::new();
    headers.insert(HOST, HeaderValue::from_static(HOST_A));
    let refused = login(Extension(state.clone()), headers, query).await;
    assert_eq!(refused.status(), StatusCode::FOUND);
    let location = refused
        .headers()
        .get(LOCATION)
        .ok_or("no Location")?
        .to_str()?;
    assert!(location.ends_with("auth_error=access_denied"), "{location}");

    let mut headers = HeaderMap::new();
    headers.insert(HOST, HeaderValue::from_static(HOST_B));
    let query = Query::try_from_uri(&Uri::from_static("/auth/login"))?;
    let other = login(Extension(state), headers, query).await;
    let location = other
        .headers()
        .get(LOCATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    assert!(
        !location.contains("auth_error"),
        "tenant B goes on to its identity provider (unreachable here), got {} {location}",
        other.status()
    );
    Ok(())
}

fn grant(tenant: Uuid) -> RefreshGrant {
    RefreshGrant {
        client_id: Uuid::now_v7().to_string(),
        grant_id: Uuid::now_v7().to_string(),
        person_id: Uuid::now_v7().to_string(),
        tenant_id: tenant,
        resource: "https://example.com/mcp".to_owned(),
        scope: "mcp:query".to_owned(),
        expires_at: u64::try_from(chrono::Utc::now().timestamp()).unwrap_or(0) + 3600,
    }
}

#[tokio::test]
#[ignore = "requires E2E_REDIS_URL pointing at a Redis (run-e2e.sh)"]
async fn boot_revokes_the_sessions_and_mcp_grants_of_the_suspended_tenant_only() -> R {
    let (cfg, a, b) = two_tenants();
    let state: Arc<AppState> = state(cfg).await?;
    let person = Uuid::now_v7();
    let in_a = [
        seed_session(&state.sessions, a, person, "https://a", "sub-1").await?,
        seed_session(&state.sessions, a, Uuid::now_v7(), "https://a", "sub-2").await?,
    ];
    let in_b = seed_session(&state.sessions, b, person, "https://b", "sub-1").await?;
    let (hash_a, hash_b) = (Uuid::now_v7().to_string(), Uuid::now_v7().to_string());
    state.mcp_oauth.put_refresh(&hash_a, &grant(a), 600).await?;
    state.mcp_oauth.put_refresh(&hash_b, &grant(b), 600).await?;

    crate::suspension::revoke_suspended(&state).await?;

    for session in &in_a {
        assert!(state.sessions.load_session(session).await?.is_none());
    }
    let now = u64::try_from(chrono::Utc::now().timestamp())?;
    assert!(
        state
            .sessions
            .list_user_sessions(&a.to_string(), &person.to_string(), now)
            .await?
            .is_empty(),
        "no session index of tenant A is left"
    );
    assert!(state.mcp_oauth.refresh(&hash_a).await?.is_none());
    assert!(state.sessions.load_session(&in_b).await?.is_some());
    assert!(state.mcp_oauth.refresh(&hash_b).await?.is_some());
    Ok(())
}
