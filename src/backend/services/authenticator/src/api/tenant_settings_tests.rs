use std::error::Error;

use axum::Extension;
use axum::body::to_bytes;
use axum::http::header::HOST;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum_extra::extract::cookie::{Cookie, CookieJar};
use secrecy::SecretString;
use uuid::Uuid;

use super::handlers::me;
use crate::api::test_support::{seed_session_with_jwt, state};
use crate::config::{AuthenticatorConfig, HostIdpConfig};
use crate::cookie::COOKIE_NAME;
use crate::tenant_settings::{FrontendSettings, NavSettings, TenantFrontendSettings};

type R = Result<(), Box<dyn Error>>;

const HOST_A: &str = "tenant-a.example";
const HOST_B: &str = "tenant-b.example";
const HOST_C: &str = "tenant-c.example";
const BODY_LIMIT_BYTES: usize = 64 * 1024;

fn host(
    tenant: Uuid,
    name: &str,
    display_name: Option<&str>,
    nav: Option<NavSettings>,
) -> HostIdpConfig {
    HostIdpConfig {
        issuer_url: format!("https://{name}/kc/realms/{name}"),
        client_id: "insight-authenticator".to_owned(),
        client_secret: Some(SecretString::from("synthetic-secret")),
        redirect_uri: Some(format!("https://{name}/auth/callback")),
        tenant_id: Some(tenant),
        display_name: display_name.map(str::to_owned),
        settings: nav.map(|nav| TenantFrontendSettings {
            frontend: Some(FrontendSettings { nav: Some(nav) }),
        }),
        ..HostIdpConfig::default()
    }
}

async fn me_body(
    state: &std::sync::Arc<crate::api::AppState>,
    tenant: Uuid,
    request_host: &'static str,
) -> Result<serde_json::Value, Box<dyn Error>> {
    let issuer = format!("https://{tenant}/kc/realms/{tenant}");
    let session =
        seed_session_with_jwt(&state.sessions, tenant, Uuid::now_v7(), &issuer, "sub", "").await?;
    let jar = CookieJar::new().add(Cookie::new(COOKIE_NAME, session.token));

    let mut headers = HeaderMap::new();
    headers.insert(HOST, HeaderValue::from_static(request_host));
    let response = me(Extension(state.clone()), jar, headers).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), BODY_LIMIT_BYTES).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[tokio::test]
#[ignore = "requires E2E_REDIS_URL pointing at a Redis (run-e2e.sh)"]
async fn each_tenant_session_gets_its_own_title_and_nav_and_never_the_other() -> R {
    let (a, b, c) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let mut cfg = AuthenticatorConfig::default();
    let nav_a = NavSettings {
        hide: Some(vec!["zone:reports".to_owned()]),
        planned: None,
    };
    let nav_b = NavSettings {
        hide: Some(vec![]),
        planned: Some(vec!["zone:aicost".to_owned()]),
    };
    cfg.idp.hosts.insert(
        HOST_A.to_owned(),
        host(a, HOST_A, Some("Example A"), Some(nav_a)),
    );
    cfg.idp.hosts.insert(
        HOST_B.to_owned(),
        host(b, HOST_B, Some("Example B"), Some(nav_b)),
    );
    cfg.idp
        .hosts
        .insert(HOST_C.to_owned(), host(c, HOST_C, None, None));
    let state = state(cfg).await?;

    let body_a = me_body(&state, a, HOST_A).await?;
    let body_b = me_body(&state, b, HOST_B).await?;
    let body_c = me_body(&state, c, HOST_C).await?;

    assert_eq!(body_a["tenant_id"], a.to_string());
    assert_eq!(body_a["tenant_display_name"], "Example A");
    assert_eq!(
        body_a["tenant_settings"],
        serde_json::json!({"frontend": {"nav": {"hide": ["zone:reports"]}}})
    );
    assert_eq!(body_b["tenant_id"], b.to_string());
    assert_eq!(body_b["tenant_display_name"], "Example B");
    assert_eq!(
        body_b["tenant_settings"],
        serde_json::json!({"frontend": {"nav": {"hide": [], "planned": ["zone:aicost"]}}})
    );
    assert!(
        body_c.get("tenant_display_name").is_none() && body_c.get("tenant_settings").is_none(),
        "a tenant with nothing set gets no tenant fields, not those of A or B: {body_c}"
    );
    Ok(())
}
