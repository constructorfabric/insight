use std::error::Error;

use axum::Extension;
use axum::body::to_bytes;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum_extra::extract::cookie::{Cookie, CookieJar};
use toolkit_security::SecurityContext;
use uuid::Uuid;

use super::{
    RevokedByTenant, admin_revoke_user_sessions, authz, back_channel_audit_tenants,
    revoke_by_sub_fallback,
};
use crate::api::test_support::{seed_session, seed_session_with_jwt, state};
use crate::config::AuthenticatorConfig;
use crate::cookie::COOKIE_NAME;
use crate::jwt::GatewayClaims;

type R = Result<(), Box<dyn Error>>;

const ISSUER_A: &str = "https://idp.example/realms/tenant-a";
const ISSUER_B: &str = "https://idp.example/realms/tenant-b";

fn admin_of(tenant_id: Uuid) -> Result<SecurityContext, Box<dyn Error>> {
    Ok(SecurityContext::builder()
        .subject_id(Uuid::now_v7())
        .subject_type("user")
        .subject_tenant_id(tenant_id)
        .token_scopes(vec!["session_admin".to_owned()])
        .build()?)
}

#[tokio::test]
#[ignore = "requires E2E_REDIS_URL pointing at a Redis (run-e2e.sh)"]
async fn admin_in_one_tenant_cannot_revoke_another_tenants_sessions() -> R {
    let state = state(AuthenticatorConfig::default()).await?;
    let (tenant_a, tenant_b, person) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let in_a = seed_session(&state.sessions, tenant_a, person, ISSUER_A, "sub-a").await?;
    let in_b = seed_session(&state.sessions, tenant_b, person, ISSUER_B, "sub-b").await?;

    let resp = admin_revoke_user_sessions(
        Extension(state.clone()),
        Extension(admin_of(tenant_a)?),
        HeaderMap::new(),
        Path(person),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_slice(&to_bytes(resp.into_body(), 4096).await?)?;
    assert_eq!(body["revoked"], 1);

    assert!(state.sessions.load_session(&in_a).await?.is_none());
    assert!(
        state.sessions.load_session(&in_b).await?.is_some(),
        "tenant A's admin must not revoke tenant B's session"
    );

    let unrelated = admin_revoke_user_sessions(
        Extension(state.clone()),
        Extension(admin_of(Uuid::now_v7())?),
        HeaderMap::new(),
        Path(person),
    )
    .await;
    assert_eq!(unrelated.status(), StatusCode::OK);
    assert!(
        state.sessions.load_session(&in_b).await?.is_some(),
        "an admin of an unrelated tenant must not reach tenant B either"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires E2E_REDIS_URL pointing at a Redis (run-e2e.sh)"]
async fn back_channel_logout_in_one_tenant_leaves_another_tenants_sessions_alone() -> R {
    let state = state(AuthenticatorConfig::default()).await?;
    let (tenant_a, tenant_b, person) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let sub = Uuid::now_v7().to_string();
    let in_a = seed_session(&state.sessions, tenant_a, person, ISSUER_A, &sub).await?;
    let in_b = seed_session(&state.sessions, tenant_b, person, ISSUER_B, &sub).await?;

    let revoked = revoke_by_sub_fallback(&state, ISSUER_A, &sub).await?;

    assert_eq!(revoked, RevokedByTenant::from([(tenant_a.to_string(), 1)]));
    assert!(state.sessions.load_session(&in_a).await?.is_none());
    assert!(
        state.sessions.load_session(&in_b).await?.is_some(),
        "a logout from tenant A's IdP must not end the tenant B session"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires E2E_REDIS_URL pointing at a Redis (run-e2e.sh)"]
async fn back_channel_logout_from_a_shared_issuer_counts_each_tenant_on_its_own() -> R {
    let state = state(AuthenticatorConfig::default()).await?;
    let (tenant_a, tenant_b) = (Uuid::now_v7(), Uuid::now_v7());
    let sub = Uuid::now_v7().to_string();
    for (tenant, sessions) in [(tenant_a, 2), (tenant_b, 1)] {
        let person = Uuid::now_v7();
        for _ in 0..sessions {
            seed_session(&state.sessions, tenant, person, ISSUER_A, &sub).await?;
        }
    }

    let revoked = revoke_by_sub_fallback(&state, ISSUER_A, &sub).await?;

    assert_eq!(
        revoked,
        RevokedByTenant::from([(tenant_a.to_string(), 2), (tenant_b.to_string(), 1)]),
        "each tenant reports only its own revoked sessions"
    );
    Ok(())
}

#[test]
fn back_channel_audit_names_each_tenant_and_never_an_empty_one() {
    let (tenant_a, tenant_b) = (Uuid::now_v7(), Uuid::now_v7());
    let two = RevokedByTenant::from([(tenant_a.to_string(), 2), (tenant_b.to_string(), 1)]);

    for (case, revoked, host, expected) in [
        ("shared issuer, two tenants", two.clone(), None, two.clone()),
        (
            "bound issuer keeps the session tenants",
            two.clone(),
            Some(tenant_a),
            two.clone(),
        ),
        (
            "bound issuer, nothing revoked",
            RevokedByTenant::new(),
            Some(tenant_b),
            RevokedByTenant::from([(tenant_b.to_string(), 0)]),
        ),
        (
            "shared issuer, nothing revoked",
            RevokedByTenant::new(),
            None,
            RevokedByTenant::new(),
        ),
    ] {
        assert_eq!(
            back_channel_audit_tenants(revoked, host),
            expected,
            "case: {case}"
        );
    }
}

#[tokio::test]
#[ignore = "requires E2E_REDIS_URL pointing at a Redis (run-e2e.sh)"]
async fn logout_everywhere_in_one_tenant_leaves_another_tenants_sessions_alone() -> R {
    let state = state(AuthenticatorConfig::default()).await?;
    let (tenant_a, tenant_b, person) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let in_a = seed_session(&state.sessions, tenant_a, person, ISSUER_A, "sub-a").await?;
    let in_b = seed_session(&state.sessions, tenant_b, person, ISSUER_B, "sub-b").await?;
    let now = u64::try_from(chrono::Utc::now().timestamp())?;

    let listed = state
        .sessions
        .list_user_sessions(&tenant_a.to_string(), &person.to_string(), now)
        .await?;
    assert_eq!(
        listed.iter().map(|(sid, _)| sid).collect::<Vec<_>>(),
        vec![&in_a],
        "the session list stays inside the caller's tenant"
    );

    let revoked = state
        .sessions
        .revoke_user_sessions(&tenant_a.to_string(), &person.to_string())
        .await?;
    assert_eq!(revoked, 1);
    assert!(state.sessions.load_session(&in_a).await?.is_none());
    assert!(state.sessions.load_session(&in_b).await?.is_some());
    Ok(())
}

#[tokio::test]
#[ignore = "requires E2E_REDIS_URL pointing at a Redis (run-e2e.sh)"]
async fn authz_names_the_tenant_of_each_sessions_own_jwt() -> R {
    let state = state(AuthenticatorConfig::default()).await?;
    let now = u64::try_from(chrono::Utc::now().timestamp())?;
    let (tenant_a, tenant_b, person) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());

    for (tenant, issuer) in [(tenant_a, ISSUER_A), (tenant_b, ISSUER_B)] {
        let jwt = state.keystore.sign(&GatewayClaims {
            sub: person.to_string(),
            tenant_id: tenant,
            roles: vec![],
            sub_type: "user".to_owned(),
            sid: Uuid::now_v7().to_string(),
            iss: "https://gw.example".to_owned(),
            aud: "insight".to_owned(),
            scope: None,
            iat: now,
            exp: now + 300,
            jti: Uuid::now_v7().to_string(),
            act: None,
        })?;
        let seeded =
            seed_session_with_jwt(&state.sessions, tenant, person, issuer, "sub", &jwt).await?;
        let jar = CookieJar::new().add(Cookie::new(COOKIE_NAME, seeded.token));

        let resp = authz(Extension(state.clone()), jar, HeaderMap::new()).await;

        assert_eq!(resp.status(), StatusCode::OK);
        let header = resp
            .headers()
            .get("x-gateway-tenant")
            .ok_or("authz answered without X-Gateway-Tenant")?;
        assert_eq!(
            header.to_str()?,
            tenant.to_string(),
            "the header must name the tenant of this session's JWT, never another one"
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires E2E_REDIS_URL pointing at a Redis (run-e2e.sh)"]
async fn authz_without_a_session_names_no_tenant() -> R {
    let state = state(AuthenticatorConfig::default()).await?;
    let jar = CookieJar::new().add(Cookie::new(COOKIE_NAME, Uuid::now_v7().to_string()));

    let resp = authz(Extension(state), jar, HeaderMap::new()).await;

    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert!(resp.headers().get("x-gateway-tenant").is_none());
    Ok(())
}
