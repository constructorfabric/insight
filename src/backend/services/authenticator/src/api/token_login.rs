use std::sync::Arc;

use axum::Extension;
use axum::body::Body;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse as _, Response};
use axum_extra::extract::cookie::CookieJar;

use super::AppState;
use super::error::OidcError;
use super::handlers::{
    ClientInfo, MAX_HOST_CHARS, SessionIdentity, build_response, correlation_id, internal_problem,
    mint_and_store_session, request_host, revoke_presented_session, sanitize_for_log,
    unauthenticated,
};
use crate::api_tokens::TokenHolder;
use crate::api_tokens::exchange::{Rejected, authenticate};
use crate::audit::{AuditAction, AuditEvent, AuditOutcome};
use crate::cookie;

const LOGIN_METHOD: &str = "api_token";
const UNKNOWN_HOST: &str = "unknown_host";
const INVALID_TOKEN: &str = "invalid_token";

pub async fn token_login(
    Extension(state): Extension<Arc<AppState>>,
    jar: CookieJar,
    headers: HeaderMap,
) -> Response {
    if !state.cfg.token_login_enabled {
        return build_response(StatusCode::NOT_FOUND, Vec::new(), Body::empty());
    }

    let host = request_host(&headers);
    let Some(oidc) = state.oidc.for_host(&host) else {
        return denied(&state, &headers, None, UNKNOWN_HOST);
    };

    let authorization = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok());
    let holder = match authenticate(
        &state.api_tokens_db,
        &state.api_token_lookup_slots,
        state.resolver.as_ref(),
        authorization,
        chrono::Utc::now(),
    )
    .await
    {
        Ok(holder) => holder,
        Err(Rejected::Unauthenticated) => {
            audit_failure(&state, &headers, None, INVALID_TOKEN);
            return unauthenticated();
        }
        Err(Rejected::Unavailable) => return unavailable(),
    };

    if let Err(denial) = crate::host_binding::check_tenant(oidc.host_tenant(), holder.tenant_id) {
        return denied(&state, &headers, Some(&holder), denial.reason());
    }

    revoke_presented_session(&state, &jar, LOGIN_METHOD).await;
    sign_in(&state, jar, &headers, &holder).await
}

async fn sign_in(
    state: &AppState,
    jar: CookieJar,
    headers: &HeaderMap,
    holder: &TokenHolder,
) -> Response {
    let identity = SessionIdentity {
        person_id: holder.person_id.to_string(),
        email: String::new(),
        tenant_id: holder.tenant_id.to_string(),
        impersonator: None,
    };
    let client = ClientInfo::from_headers(headers);
    let (session_id, token) = match mint_and_store_session(state, None, &identity, &client).await {
        Ok(minted) => minted,
        Err(e) => return internal_problem("create_session", &e),
    };

    state.audit.emit(AuditEvent {
        action: AuditAction::Login,
        outcome: AuditOutcome::Success,
        tenant_id: identity.tenant_id,
        actor_person_id: identity.person_id,
        actor_ip: client.ip,
        actor_user_agent: client.user_agent,
        correlation_id: correlation_id(headers),
        resource_type: "session",
        resource_id: session_id,
        details: serde_json::json!({
            "method": LOGIN_METHOD,
            "token_id": holder.token_id,
        }),
    });
    let jar = jar.add(cookie::session_cookie(
        &token,
        state.cfg.session_ttl_seconds,
    ));
    (jar, StatusCode::NO_CONTENT).into_response()
}

fn denied(
    state: &AppState,
    headers: &HeaderMap,
    holder: Option<&TokenHolder>,
    reason: &'static str,
) -> Response {
    let host = sanitize_for_log(&request_host(headers), MAX_HOST_CHARS);
    tracing::warn!(
        target: "audit",
        event = "token_login_denied",
        reason,
        host,
        token_id = holder.map(|h| h.token_id.to_string()).unwrap_or_default(),
        "Token sign-in denied."
    );
    audit_failure(state, headers, holder, reason);
    OidcError::permission_denied()
        .with_reason(reason)
        .create()
        .into_response()
}

fn audit_failure(
    state: &AppState,
    headers: &HeaderMap,
    holder: Option<&TokenHolder>,
    reason: &'static str,
) {
    let host = sanitize_for_log(&request_host(headers), MAX_HOST_CHARS);
    let client = ClientInfo::from_headers(headers);
    state.audit.emit(AuditEvent {
        action: AuditAction::Login,
        outcome: AuditOutcome::Failure,
        tenant_id: holder.map(|h| h.tenant_id.to_string()).unwrap_or_default(),
        actor_person_id: holder.map(|h| h.person_id.to_string()).unwrap_or_default(),
        actor_ip: client.ip,
        actor_user_agent: client.user_agent,
        correlation_id: correlation_id(headers),
        resource_type: "session",
        resource_id: String::new(),
        details: serde_json::json!({
            "method": LOGIN_METHOD,
            "reason": reason,
            "host": host,
        }),
    });
}

fn unavailable() -> Response {
    build_response(
        StatusCode::SERVICE_UNAVAILABLE,
        vec![(CACHE_CONTROL.clone(), "no-store".to_owned())],
        Body::empty(),
    )
}
