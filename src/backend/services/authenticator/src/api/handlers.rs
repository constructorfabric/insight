use anyhow::Context as _;
use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Extension;
use axum::body::Body;
use axum::extract::Query;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, LOCATION};
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse as _, Response};
use axum_extra::extract::cookie::CookieJar;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use insight_audit::{Action, Actor, Event, Outcome, Target, TenantId};
use serde::Deserialize;
use uuid::Uuid;

use crate::api::AppState;
use crate::api::error::{OidcError, SessionError};
use crate::config::SiteRelativePath;
use crate::cookie;
use crate::identity::PersonResolution;
use crate::jwt::{GatewayClaims, signable_tenant};
use crate::session::{Impersonator, LoginState, NewSession, SessionRecord};

// INVARIANT: below REQUEST_TIMEOUT_MS in src/frontend/src/auth/refresh.ts, as the cookie rotates before this wait.
const ROLES_CONVERGE_BUDGET_SECS: u64 = 3;
const VIEW_AS_ROLE: &str = "admin";
const OWNER_ROLE: &str = "owner";
const JWT_TRAVEL_MARGIN_SECONDS: u64 = 60;
const MAX_LOGGED_IDP_ERROR_CHARS: usize = 200;
pub(super) const MAX_HOST_CHARS: usize = 255;
const MAX_EMAIL_CHARS: usize = 254;

pub(crate) static X_GATEWAY_JWT: HeaderName = HeaderName::from_static("x-gateway-jwt");
pub(crate) static X_GATEWAY_TENANT: HeaderName = HeaderName::from_static("x-gateway-tenant");
pub(crate) static X_GATEWAY_HOST: HeaderName = HeaderName::from_static("x-gateway-host");

#[derive(Debug, Deserialize)]
pub struct LoginParams {
    #[serde(default)]
    return_to: Option<String>,
    #[serde(default, rename = "__override")]
    override_email: Option<String>,
}

pub async fn login(
    Extension(state): Extension<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    Query(params): Query<LoginParams>,
) -> Response {
    let host = request_host(&headers);
    let Some(oidc) = state.oidc.for_host(&host) else {
        return login_denied_unknown_host(&host);
    };
    if let Some(tenant) = oidc.host_tenant()
        && state.cfg.idp.is_suspended(tenant)
    {
        return login_denied_suspended(&state, &headers, &tenant.to_string());
    }

    let return_to = match params.return_to.as_deref() {
        Some(return_to) if is_mcp_oauth_return(return_to) => return_to.to_owned(),
        candidate => sanitize_return_to(
            candidate,
            state.cfg.default_return_to.as_str(),
            &state.cfg.return_to_prefix,
        ),
    };

    let override_email = match params
        .override_email
        .as_deref()
        .map(sanitize_override_email)
    {
        Some(email) if !email.is_empty() && state.cfg.dev_impersonation_enabled => email,
        Some(email) if !email.is_empty() => {
            tracing::warn!(
                target: "audit",
                event = "login_override_ignored",
                "__override presented but override_enabled=false: ignored"
            );
            String::new()
        }
        _ => String::new(),
    };

    let now = now_secs();
    match state.sessions.live_login_states(now).await {
        Ok(live) if live >= state.cfg.rate_limit.login_state_max => {
            tracing::warn!(
                live,
                "login-state cap reached: refusing /auth/login with 429"
            );
            return too_many_requests("login_state_cap", 30);
        }
        Ok(_) => {}
        Err(e) => return internal_problem("login_state_count", &e),
    }

    let start = match oidc.authorize(&state.cfg.oidc_scopes).await {
        Ok(s) => s,
        Err(e) => return internal_problem("oidc_authorize", &e),
    };

    if let Err(e) = state
        .sessions
        .put_login_state(
            &start.state,
            &LoginState {
                pkce_verifier: start.pkce_verifier,
                nonce: start.nonce,
                return_to,
                issuer: oidc.issuer().to_owned(),
                override_email,
            },
            300,
            now,
        )
        .await
    {
        return internal_problem("login_state_store", &e);
    }

    build_response(
        StatusCode::FOUND,
        vec![(LOCATION.clone(), start.url)],
        Body::empty(),
    )
}

#[derive(Debug, Deserialize)]
pub struct CallbackParams {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_description: Option<String>,
}

#[derive(Debug, Clone, Copy)]
enum LoginError {
    IdpError,
    InvalidCallback,
    StateExpired,
    AccessDenied,
    ExchangeFailed,
}

impl LoginError {
    fn as_str(self) -> &'static str {
        match self {
            Self::IdpError => "idp_error",
            Self::InvalidCallback => "invalid_callback",
            Self::StateExpired => "state_expired",
            Self::AccessDenied => "access_denied",
            Self::ExchangeFailed => "exchange_failed",
        }
    }
}

fn login_error_redirect(default_return_to: &SiteRelativePath, error: LoginError) -> Response {
    let default_return_to = default_return_to.as_str();
    let sep = if default_return_to.contains('?') {
        '&'
    } else {
        '?'
    };
    build_response(
        StatusCode::FOUND,
        vec![(
            LOCATION.clone(),
            format!("{default_return_to}{sep}auth_error={}", error.as_str()),
        )],
        Body::empty(),
    )
}

// Pedantic length lint: one linear login flow with per-step error mapping.
#[allow(clippy::too_many_lines)]
pub async fn callback(
    Extension(state): Extension<Arc<AppState>>,
    jar: CookieJar,
    headers: axum::http::HeaderMap,
    Query(params): Query<CallbackParams>,
) -> Response {
    if let Some(err) = params.error {
        let description = params.error_description.as_deref().unwrap_or("");
        tracing::warn!(
            error = %sanitize_for_log(&err, MAX_LOGGED_IDP_ERROR_CHARS),
            error_description = %sanitize_for_log(description, MAX_LOGGED_IDP_ERROR_CHARS),
            "IdP reported an error at /auth/callback"
        );
        return login_error_redirect(&state.cfg.default_return_to, LoginError::IdpError);
    }
    let (Some(code), Some(oidc_state)) = (params.code, params.state) else {
        return login_error_redirect(&state.cfg.default_return_to, LoginError::InvalidCallback);
    };

    if !rate_limit_or_open(&state, "callback", &oidc_state, {
        crate::ratelimit::BucketSpec {
            burst: state.cfg.rate_limit.callback_burst,
            per_minute: state.cfg.rate_limit.callback_per_minute,
        }
    })
    .await
    {
        return too_many_requests("callback_rate_limited", 10);
    }

    let login_state = match state.sessions.take_login_state(&oidc_state).await {
        Ok(Some(ls)) => ls,
        Ok(None) => {
            return login_error_redirect(&state.cfg.default_return_to, LoginError::StateExpired);
        }
        Err(e) => return internal_problem("login_state_take", &e),
    };

    let Some(oidc) = state.oidc.for_stored_issuer(&login_state.issuer) else {
        tracing::warn!(
            target: "audit",
            event = "callback_denied_unknown_issuer",
            issuer = %login_state.issuer,
            "callback denied: login state names an issuer that is no longer configured"
        );
        return login_error_redirect(&state.cfg.default_return_to, LoginError::AccessDenied);
    };

    let mut idp = match oidc
        .exchange_code_pkce(&code, &login_state.pkce_verifier, &login_state.nonce)
        .await
    {
        Ok(idp) => idp,
        Err(crate::oidc::ExchangeError::Exchange(e)) => {
            tracing::warn!(
                error = format!("{e:#}"),
                "oidc code exchange / id_token validation failed"
            );
            return login_error_redirect(&state.cfg.default_return_to, LoginError::ExchangeFailed);
        }
        Err(crate::oidc::ExchangeError::UnresolvableLogin(e)) => {
            tracing::warn!(
                target: "audit",
                event = "login_denied_unresolvable_login",
                error = format!("{e:#}"),
                "Login denied: the id_token names no IdP or external id that this install resolves."
            );
            return login_error_redirect(&state.cfg.default_return_to, LoginError::AccessDenied);
        }
        Err(crate::oidc::ExchangeError::InvalidTenant { sub }) => {
            return login_denied_invalid_tenant(&state, &sub);
        }
    };

    let Some(tenant_id) = crate::oidc::login_tenant(&idp.identity.tenant_id) else {
        return login_denied_invalid_tenant(&state, &idp.identity.sub);
    };
    idp.identity.tenant_id = tenant_id.to_string();
    if state.cfg.idp.is_suspended(tenant_id) {
        return login_denied_suspended(&state, &headers, &idp.identity.tenant_id);
    }

    let callback_host_client = state.oidc.for_host(&request_host(&headers));
    if let Err(denial) = crate::host_binding::check(
        oidc.issuer(),
        callback_host_client
            .as_deref()
            .map(crate::oidc::OidcClient::issuer),
        oidc.host_tenant(),
        tenant_id,
    ) {
        return login_denied_host_binding(&state, &headers, &idp, denial);
    }

    revoke_presented_session(&state, &jar, "oidc").await;

    let resolved = match state.resolver.resolve(&idp.identity).await {
        Ok(Some(p)) => Ok(Some(p)),
        Ok(None) if state.cfg.idp.provision_on_login => {
            state.resolver.provision(&idp.identity).await
        }
        other => other,
    };

    let resolution = match resolved {
        Ok(Some(p)) => p,
        Ok(None) => {
            tracing::warn!(
                target: "audit",
                event = "login_denied_unknown_person",
                idp_sub = %idp.identity.sub,
                "login denied: no matching person in Identity"
            );
            let client = ClientInfo::from_headers(&headers);
            state.audit.emit_for(&idp.identity.tenant_id, |tenant| {
                login_audit(
                    tenant,
                    Outcome::Failure,
                    Actor::anonymous(),
                    &client,
                    &headers,
                    "",
                )
                .details(serde_json::json!({
                    "reason": "unknown_person",
                    "idp_sub": idp.identity.sub,
                }))
            });
            return login_error_redirect(&state.cfg.default_return_to, LoginError::AccessDenied);
        }
        Err(e) => return internal_problem("person_resolution", &e),
    };

    let client = ClientInfo::from_headers(&headers);
    let identity =
        match resolve_override(&state, &login_state, &idp, &resolution, &client, &headers).await {
            Ok(identity) => identity,
            Err(resp) => return *resp,
        };

    let return_to = login_state.return_to.clone();
    match mint_and_store_session(&state, Some(&idp), &identity, &client).await {
        Ok((session_id, token)) => {
            let mut details = serde_json::json!({ "idp_sub": idp.identity.sub });
            if identity
                .impersonator
                .as_ref()
                .is_some_and(|impersonator| !impersonator.email.is_empty())
            {
                details["override"] = serde_json::json!({
                    "person_id": identity.person_id,
                    "email": identity.email,
                });
            }
            state.audit.emit_for(&identity.tenant_id, |tenant| {
                let actor = Actor::person(&identity.person_id);
                login_audit(
                    tenant,
                    Outcome::Success,
                    actor,
                    &client,
                    &headers,
                    &session_id,
                )
                .impersonator(identity.impersonator.as_ref().map(|real| {
                    insight_audit::Impersonator {
                        person_id: real.person_id.clone(),
                    }
                }))
                .details(details)
            });
            let jar = jar.add(cookie::session_cookie(
                &token,
                state.cfg.session_ttl_seconds,
            ));
            let response = if is_mcp_oauth_return(&return_to) {
                crate::mcp_oauth::handlers::login_continuation_page(&return_to)
            } else {
                build_response(
                    StatusCode::FOUND,
                    vec![(LOCATION.clone(), return_to)],
                    Body::empty(),
                )
            };
            (jar, response).into_response()
        }
        Err(e) => internal_problem("create_session", &e),
    }
}

pub(crate) fn request_host(headers: &axum::http::HeaderMap) -> String {
    headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

fn login_denied_invalid_tenant(state: &AppState, idp_sub: &str) -> Response {
    tracing::warn!(
        target: "audit",
        event = "login_denied_invalid_tenant",
        idp_sub = %idp_sub,
        "Login denied: the id_token tenant claim is missing or is not a UUID."
    );
    login_error_redirect(&state.cfg.default_return_to, LoginError::AccessDenied)
}

fn login_denied_unknown_host(host: &str) -> Response {
    let host = sanitize_for_log(host, MAX_HOST_CHARS);
    tracing::warn!(
        target: "audit",
        event = "login_denied_unknown_host",
        host,
        "login denied: request Host matches no configured issuer"
    );
    OidcError::permission_denied()
        .with_reason("unknown_host")
        .create()
        .into_response()
}

fn login_denied_suspended(
    state: &AppState,
    headers: &axum::http::HeaderMap,
    tenant_id: &str,
) -> Response {
    tracing::warn!(
        target: "audit",
        event = "login_denied_tenant_suspended",
        tenant_id,
        "Login denied: the tenant is suspended."
    );
    let client = ClientInfo::from_headers(headers);
    state.audit.emit_for(tenant_id, |tenant| {
        login_audit(
            tenant,
            Outcome::Failure,
            Actor::anonymous(),
            &client,
            headers,
            "",
        )
        .details(serde_json::json!({ "reason": "tenant_suspended" }))
    });
    login_error_redirect(&state.cfg.default_return_to, LoginError::AccessDenied)
}

fn login_denied_host_binding(
    state: &AppState,
    headers: &axum::http::HeaderMap,
    idp: &crate::oidc::AuthenticatedIdp,
    denial: crate::host_binding::HostBindingDenial,
) -> Response {
    let host = sanitize_for_log(&request_host(headers), MAX_HOST_CHARS);
    tracing::warn!(
        target: "audit",
        event = "login_denied_host_binding",
        reason = denial.reason(),
        host,
        idp_sub = %idp.identity.sub,
        "Login denied: the callback Host or its tenant does not match the sign-in."
    );
    let client = ClientInfo::from_headers(headers);
    state.audit.emit_for(&idp.identity.tenant_id, |tenant| {
        login_audit(
            tenant,
            Outcome::Failure,
            Actor::anonymous(),
            &client,
            headers,
            "",
        )
        .details(serde_json::json!({
            "reason": denial.reason(),
            "host": host,
            "idp_sub": idp.identity.sub,
        }))
    });
    login_error_redirect(&state.cfg.default_return_to, LoginError::AccessDenied)
}

pub(super) struct ClientInfo {
    pub(super) user_agent: String,
    pub(super) ip: String,
}

impl ClientInfo {
    pub(super) fn from_headers(headers: &axum::http::HeaderMap) -> Self {
        let header = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
        };
        let mut user_agent = header("user-agent").to_owned();
        user_agent.truncate(256);
        Self {
            user_agent,
            ip: gateway_observed_client_ip(headers),
        }
    }
}

fn gateway_observed_client_ip(headers: &axum::http::HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .rsplit(',')
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

pub(crate) fn correlation_id(headers: &axum::http::HeaderMap) -> String {
    headers
        .get("x-correlation-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

pub(super) fn login_audit(
    tenant: TenantId,
    outcome: Outcome,
    actor: Actor,
    client: &ClientInfo,
    headers: &axum::http::HeaderMap,
    session_id: &str,
) -> Event {
    Event::new(
        tenant,
        Action::Login,
        outcome,
        actor.from_client(&client.ip, &client.user_agent),
        Target::new("session", session_id),
    )
    .request_id(&correlation_id(headers))
}

fn emit_session_audit(
    state: &AppState,
    action: Action,
    record: &SessionRecord,
    resource_id: &str,
    headers: &axum::http::HeaderMap,
    details: serde_json::Value,
) {
    state.audit.emit_for(&record.tenant_id, |tenant| {
        Event::new(
            tenant,
            action,
            Outcome::Success,
            Actor::person(&record.person_id).from_client(&record.ip, &record.user_agent),
            Target::new("session", resource_id),
        )
        .impersonator(record.audit_impersonator())
        .request_id(&correlation_id(headers))
        .details(details)
    });
}

pub(super) struct SessionIdentity {
    pub(super) person_id: String,
    pub(super) email: String,
    pub(super) tenant_id: String,
    pub(super) impersonator: Option<Impersonator>,
}

async fn resolve_override(
    state: &AppState,
    login_state: &LoginState,
    idp: &crate::oidc::AuthenticatedIdp,
    resolution: &PersonResolution,
    client: &ClientInfo,
    headers: &axum::http::HeaderMap,
) -> Result<SessionIdentity, Box<Response>> {
    let target_email = login_state.override_email.trim();
    if target_email.is_empty() || !state.cfg.dev_impersonation_enabled {
        return Ok(SessionIdentity {
            person_id: resolution.person_id.clone(),
            email: idp.identity.email.clone(),
            tenant_id: resolution.tenant_id.clone(),
            impersonator: None,
        });
    }

    let caller_roles = state
        .resolver
        .active_roles(&resolution.person_id, &resolution.tenant_id)
        .await
        .map_err(|e| Box::new(internal_problem("view_as_roles", &e)))?;
    if !may_view_as(&caller_roles) {
        tracing::warn!(
            target: "audit",
            event = "login_override_not_admin",
            impersonator_person_id = %resolution.person_id,
            "view-as override denied: the caller has no admin role"
        );
        return Err(Box::new(deny_override(
            state,
            idp,
            resolution,
            client,
            headers,
            "override_not_admin",
            target_email,
        )));
    }

    let target = crate::identity::IdpIdentity {
        sub: String::new(),
        email: target_email.to_owned(),
        tenant_id: idp.identity.tenant_id.clone(),
        resolve_by: crate::identity::ResolveTarget::Email(target_email.to_owned()),
    };
    match state.resolver.resolve(&target).await {
        Ok(Some(t)) => {
            let target_roles = state
                .resolver
                .active_roles(&t.person_id, &t.tenant_id)
                .await
                .map_err(|e| Box::new(internal_problem("view_as_target_roles", &e)))?;
            if !may_view_as_target(&caller_roles, &target_roles) {
                tracing::warn!(
                    target: "audit",
                    event = "login_override_not_owner",
                    impersonator_person_id = %resolution.person_id,
                    person_id = %t.person_id,
                    "view-as override denied: the target is an owner and the caller has no owner role"
                );
                return Err(Box::new(deny_override(
                    state,
                    idp,
                    resolution,
                    client,
                    headers,
                    "override_not_owner",
                    target_email,
                )));
            }
            tracing::warn!(
                target: "audit",
                event = "login_override",
                impersonator_person_id = %resolution.person_id,
                person_id = %t.person_id,
                "view-as override: minting the session for another person"
            );
            Ok(SessionIdentity {
                person_id: t.person_id,
                email: target_email.to_owned(),
                tenant_id: t.tenant_id,
                impersonator: Some(Impersonator {
                    person_id: resolution.person_id.clone(),
                    email: idp.identity.email.clone(),
                }),
            })
        }
        Ok(None) => {
            tracing::warn!(
                target: "audit",
                event = "login_override_unknown_person",
                impersonator_person_id = %resolution.person_id,
                "view-as override denied: no matching person in Identity"
            );
            Err(Box::new(deny_override(
                state,
                idp,
                resolution,
                client,
                headers,
                "override_unknown_person",
                target_email,
            )))
        }
        Err(e) => Err(Box::new(internal_problem("person_resolution", &e))),
    }
}

fn may_view_as(caller_roles: &[String]) -> bool {
    holds(caller_roles, VIEW_AS_ROLE)
}

fn may_view_as_target(caller_roles: &[String], target_roles: &[String]) -> bool {
    !holds(target_roles, OWNER_ROLE) || holds(caller_roles, OWNER_ROLE)
}

fn holds(roles: &[String], wanted: &str) -> bool {
    roles.iter().any(|role| role == wanted)
}

fn deny_override(
    state: &AppState,
    idp: &crate::oidc::AuthenticatedIdp,
    resolution: &PersonResolution,
    client: &ClientInfo,
    headers: &axum::http::HeaderMap,
    reason: &'static str,
    target_email: &str,
) -> Response {
    state.audit.emit_for(&idp.identity.tenant_id, |tenant| {
        let actor = Actor::person(&resolution.person_id);
        login_audit(tenant, Outcome::Failure, actor, client, headers, "").details(
            serde_json::json!({
                "reason": reason,
                "override_email": target_email,
            }),
        )
    });
    login_error_redirect(&state.cfg.default_return_to, LoginError::AccessDenied)
}

pub(super) async fn revoke_presented_session(
    state: &AppState,
    jar: &CookieJar,
    method: &'static str,
) {
    if let Some(old_token) = cookie::read(jar)
        && let Ok(Some((old_sid, _))) = state.sessions.resolve_by_token(&old_token).await
    {
        let _ = state.sessions.revoke_session(&old_sid).await;
        tracing::info!(session_id = %old_sid, method, "session-fixation guard: revoked presented session");
    }
}

pub(super) async fn mint_and_store_session(
    state: &AppState,
    idp: Option<&crate::oidc::AuthenticatedIdp>,
    identity: &SessionIdentity,
    client: &ClientInfo,
) -> anyhow::Result<(String, String)> {
    let now = now_secs();
    let cfg = &state.cfg;
    let expires_at = now + cfg.session_ttl_seconds;
    let mut absolute_expires_at = now + cfg.session_absolute_lifetime_seconds;
    let refresh_token = idp.and_then(|idp| idp.refresh_token.clone());
    let expires_in = idp.and_then(|idp| idp.expires_in);

    if refresh_token.is_none()
        && cfg.idp.no_refresh_token_policy == crate::config::NoRefreshTokenPolicy::Strict
        && let Some(ttl) = expires_in
    {
        absolute_expires_at = absolute_expires_at.min(now + ttl);
        tracing::debug!(
            cap = absolute_expires_at,
            "no IdP refresh token: strict policy caps the session at the IdP token lifetime"
        );
    }
    let expires_at = expires_at.min(absolute_expires_at);

    let session_id = Uuid::now_v7().to_string();
    let token = csprng_token()?;
    let csrf_token = csprng_token()?;

    let roles = session_roles(state, &identity.person_id, &identity.tenant_id).await;

    let exp = (now + cfg.jwt_ttl_seconds).min(absolute_expires_at);
    let claims = GatewayClaims {
        sub: identity.person_id.clone(),
        tenant_id: signable_tenant(&identity.tenant_id)
            .with_context(|| format!("gateway JWT for sub={}", identity.person_id))?,
        roles: roles.clone(),
        sub_type: "user".to_owned(),
        sid: session_id.clone(),
        iss: cfg.gateway_issuer.clone(),
        aud: cfg.jwt_audience.clone(),
        scope: None,
        iat: now,
        exp,
        jti: Uuid::now_v7().to_string(),
        act: identity.impersonator.as_ref().map(Impersonator::act_claim),
    };
    let jwt = state.keystore.sign(&claims)?;

    let refresh_due_at = if cfg.idp.refresh_enabled && refresh_token.is_some() {
        expires_in.map(|ttl| {
            let base = now + ttl.saturating_sub(cfg.idp.refresh_safety_margin_seconds);
            base.saturating_add_signed(jitter_seconds(cfg.idp.refresh_due_jitter_seconds))
        })
    } else {
        None
    };

    let record = SessionRecord {
        person_id: identity.person_id.clone(),
        email: identity.email.clone(),
        tenant_id: identity.tenant_id.clone(),
        roles,
        idp_iss: idp.map(|idp| idp.issuer.clone()).unwrap_or_default(),
        idp_sub: idp.map(|idp| idp.identity.sub.clone()).unwrap_or_default(),
        idp_sid: idp.and_then(|idp| idp.idp_sid.clone()),
        id_token: idp.map(|idp| idp.id_token.clone()).unwrap_or_default(),
        idp_refresh_token: refresh_token,
        idp_access_expires_at: expires_in.map(|ttl| now + ttl),
        created_at: now,
        expires_at,
        absolute_expires_at,
        user_agent: client.user_agent.clone(),
        ip: client.ip.clone(),
        csrf_token,
        current_token: token.clone(),
        impersonator: identity.impersonator.clone(),
    };

    state
        .sessions
        .create_session(&NewSession {
            session_id: session_id.clone(),
            token: token.clone(),
            record,
            jwt,
            jwt_reissue_after_seconds: cfg.jwt_reissue_after_seconds,
            refresh_due_at,
        })
        .await?;

    Ok((session_id, token))
}

async fn session_roles(state: &AppState, person_id: &str, tenant_id: &str) -> Vec<String> {
    let fetched = state.resolver.active_roles(person_id, tenant_id).await;
    if let Err(e) = &fetched {
        tracing::warn!(
            error = format!("{e:#}"),
            "identity roles fetch failed: falling back to default_roles"
        );
    }
    effective_roles(fetched.ok(), &state.cfg.default_roles)
}

fn effective_roles(fetched: Option<Vec<String>>, default_roles: &[String]) -> Vec<String> {
    match fetched {
        Some(roles) if !roles.is_empty() => roles,
        Some(_) | None => default_roles.to_vec(),
    }
}

#[derive(Debug, Deserialize)]
pub struct ApiTokenAuthzParams {
    resource: Option<String>,
    scope: Option<String>,
}

pub async fn api_token_authz(
    Extension(state): Extension<Arc<AppState>>,
    Query(params): Query<ApiTokenAuthzParams>,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(asked) = crate::api_tokens::exchange::Asked::parse(
        params.resource.as_deref(),
        params.scope.as_deref(),
        &state.cfg.mcp_oauth.public_url,
    ) else {
        tracing::warn!(
            resource = ?params.resource,
            scope = ?params.scope,
            "API token exchange refused: the gateway named a resource or a scope that takes no personal token"
        );
        return build_response(
            StatusCode::BAD_REQUEST,
            vec![(CACHE_CONTROL.clone(), "no-store".to_owned())],
            Body::empty(),
        );
    };
    let authorization = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    let request_id = correlation_id(&headers);
    let host = gateway_host(&headers);

    crate::api_tokens::exchange::respond(
        &crate::api_tokens::exchange::ExchangeEnv {
            db: &state.api_tokens_db,
            slots: &state.api_token_lookup_slots,
            keystore: &state.keystore,
            cfg: &state.cfg,
            resolver: state.resolver.as_ref(),
            audit: &state.audit,
            correlation_id: &request_id,
            request_host: &host,
            host_tenant: crate::host_binding::HostTenant::of(&state.oidc, &host),
        },
        authorization,
        asked,
        chrono::Utc::now(),
    )
    .await
}

#[derive(Debug)]
struct LiveSession {
    token: String,
    session_id: String,
    record: SessionRecord,
}

#[derive(Debug)]
enum NoLiveSession {
    Absent,
    StoreUnavailable(anyhow::Error),
}

impl NoLiveSession {
    fn response(self) -> Response {
        match self {
            Self::Absent => unauthenticated(),
            Self::StoreUnavailable(e) => internal_problem("session_store", &e),
        }
    }
}

async fn resolve_live_session(
    state: &AppState,
    jar: &CookieJar,
    request_host: &str,
    now: u64,
) -> Result<LiveSession, NoLiveSession> {
    let token = cookie::read(jar).ok_or(NoLiveSession::Absent)?;
    let (session_id, record) = state
        .sessions
        .resolve_by_token(&token)
        .await
        .map_err(NoLiveSession::StoreUnavailable)?
        .ok_or(NoLiveSession::Absent)?;
    if record.has_expired(now) {
        return Err(NoLiveSession::Absent);
    }
    if state.cfg.idp.is_suspended_str(&record.tenant_id) {
        tracing::warn!(
            target: "audit",
            event = "session_denied_tenant_suspended",
            session_id = %session_id,
            tenant_id = %record.tenant_id,
            "Session refused and revoked: the tenant is suspended."
        );
        state
            .sessions
            .revoke_session(&session_id)
            .await
            .map_err(NoLiveSession::StoreUnavailable)?;
        return Err(NoLiveSession::Absent);
    }
    if !on_own_host(state, request_host, &session_id, &record) {
        return Err(NoLiveSession::Absent);
    }
    Ok(LiveSession {
        token,
        session_id,
        record,
    })
}

fn on_own_host(
    state: &AppState,
    request_host: &str,
    session_id: &str,
    record: &SessionRecord,
) -> bool {
    let Err(denial) =
        crate::host_binding::check_request_host(&state.oidc, request_host, &record.tenant_id)
    else {
        return true;
    };
    tracing::warn!(
        target: "audit",
        event = "session_denied_other_host",
        reason = denial.reason(),
        session_id = %session_id,
        tenant_id = %record.tenant_id,
        host = %sanitize_for_log(request_host, MAX_HOST_CHARS),
        "Session refused: the request Host does not belong to the tenant of the session."
    );
    false
}

fn gateway_host(headers: &axum::http::HeaderMap) -> String {
    headers
        .get(&X_GATEWAY_HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

pub async fn authz(
    Extension(state): Extension<Arc<AppState>>,
    jar: CookieJar,
    headers: axum::http::HeaderMap,
) -> Response {
    let now = now_secs();
    let LiveSession {
        session_id, record, ..
    } = match resolve_live_session(&state, &jar, &gateway_host(&headers), now).await {
        Ok(live) => live,
        Err(NoLiveSession::StoreUnavailable(e)) => {
            tracing::warn!(error = %e, "authz: session store unavailable");
            return internal_problem("session_store", &e);
        }
        Err(NoLiveSession::Absent) => return unauthenticated(),
    };

    let jwt = match state.sessions.get_linked_jwt(&session_id).await {
        Ok(Some(jwt)) => jwt,
        Ok(None) => match reissue_jwt(&state, &session_id, &record, now).await {
            Ok(jwt) => jwt,
            Err(e) => return internal_problem("jwt_reissue", &e),
        },
        Err(e) => return internal_problem("linked_jwt_read", &e),
    };

    let exp = jwt_exp(&jwt).unwrap_or(now + state.cfg.jwt_ttl_seconds);
    let cache_control = cache_control_for(exp, now, state.cfg.authz_cache_max_age_seconds);
    let bearer = format!("Bearer {jwt}");

    let mut headers = vec![
        (X_GATEWAY_JWT.clone(), bearer),
        (CACHE_CONTROL.clone(), cache_control),
    ];
    if let Some(tenant) = jwt_tenant(&jwt) {
        headers.push((X_GATEWAY_TENANT.clone(), tenant.to_string()));
    }
    build_response(StatusCode::OK, headers, Body::empty())
}

async fn reissue_jwt(
    state: &AppState,
    session_id: &str,
    record: &SessionRecord,
    now: u64,
) -> anyhow::Result<String> {
    let exp = (now + state.cfg.jwt_ttl_seconds).min(record.absolute_expires_at);
    let claims = GatewayClaims {
        sub: record.person_id.clone(),
        tenant_id: signable_tenant(&record.tenant_id)
            .with_context(|| format!("gateway JWT for sub={}", record.person_id))?,
        roles: record.roles.clone(),
        sub_type: "user".to_owned(),
        sid: session_id.to_owned(),
        iss: state.cfg.gateway_issuer.clone(),
        aud: state.cfg.jwt_audience.clone(),
        scope: None,
        iat: now,
        exp,
        jti: Uuid::now_v7().to_string(),
        act: record.impersonator.as_ref().map(Impersonator::act_claim),
    };
    let jwt = state.keystore.sign(&claims)?;
    let won = state
        .sessions
        .store_reissued_jwt(session_id, &jwt, state.cfg.jwt_reissue_after_seconds)
        .await?;
    if won {
        Ok(jwt)
    } else {
        Ok(state
            .sessions
            .get_linked_jwt(session_id)
            .await?
            .unwrap_or(jwt))
    }
}

/// `cf-gears-oidc-authn-plugin` resolves the JWKS only through this discovery
/// document's `jwks_uri`; it accepts no directly-configured JWKS URL.
pub async fn openid_configuration(Extension(state): Extension<Arc<AppState>>) -> Response {
    let issuer = state.cfg.gateway_issuer.trim_end_matches('/');
    let body = serde_json::json!({
        "issuer": issuer,
        "jwks_uri": format!("{issuer}/.well-known/jwks.json"),
        "id_token_signing_alg_values_supported": ["ES256"],
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
    })
    .to_string();
    build_response(
        StatusCode::OK,
        vec![
            (CONTENT_TYPE.clone(), "application/json".to_owned()),
            (CACHE_CONTROL.clone(), "public, max-age=3600".to_owned()),
        ],
        Body::from(body),
    )
}

pub async fn jwks(Extension(state): Extension<Arc<AppState>>) -> Response {
    let body = state.keystore.jwks().to_string();
    build_response(
        StatusCode::OK,
        vec![
            (CONTENT_TYPE.clone(), "application/json".to_owned()),
            (CACHE_CONTROL.clone(), "public, max-age=3600".to_owned()),
        ],
        Body::from(body),
    )
}

pub async fn me(
    Extension(state): Extension<Arc<AppState>>,
    jar: CookieJar,
    headers: axum::http::HeaderMap,
) -> Response {
    let record = match resolve_live_session(&state, &jar, &request_host(&headers), now_secs()).await
    {
        Ok(live) => live.record,
        Err(no_session) => return no_session.response(),
    };

    let refresh_at = refresh_at_for(&state.cfg, record.expires_at);

    let mut body = serde_json::json!({
        "user": record.person_id,
        "email": record.email,
        "tenant_id": record.tenant_id,
        "roles": record.roles,
        "expires_at": record.expires_at,
        "refresh_at": refresh_at,
        "csrf_token": record.csrf_token,
    });
    if let Some(impersonator) = &record.impersonator
        && !impersonator.email.is_empty()
    {
        body["impersonator_email"] = serde_json::Value::String(impersonator.email.clone());
    }
    for (key, value) in crate::tenant_settings::me_fields(&state.cfg.idp, &record.tenant_id) {
        body[key] = value;
    }
    json_ok(body.to_string())
}

pub async fn csrf(
    Extension(state): Extension<Arc<AppState>>,
    jar: CookieJar,
    headers: axum::http::HeaderMap,
) -> Response {
    let record = match resolve_live_session(&state, &jar, &request_host(&headers), now_secs()).await
    {
        Ok(live) => live.record,
        Err(no_session) => return no_session.response(),
    };
    json_ok(serde_json::json!({ "csrf_token": record.csrf_token }).to_string())
}

pub async fn refresh(
    Extension(state): Extension<Arc<AppState>>,
    jar: CookieJar,
    headers: axum::http::HeaderMap,
) -> Response {
    let now = now_secs();
    let LiveSession {
        token,
        session_id,
        record,
    } = match resolve_live_session(&state, &jar, &request_host(&headers), now).await {
        Ok(live) => live,
        Err(NoLiveSession::Absent) => return unauthenticated_clear_cookie(jar),
        Err(store_unavailable) => return store_unavailable.response(),
    };
    if Uuid::parse_str(&record.tenant_id).is_err() {
        return revoke_invalid_tenant_session(&state, jar, &session_id).await;
    }

    if !rate_limit_or_open(&state, "refresh", &session_id, {
        crate::ratelimit::BucketSpec {
            burst: state.cfg.rate_limit.refresh_burst,
            per_minute: state.cfg.rate_limit.refresh_per_minute,
        }
    })
    .await
    {
        return too_many_requests("refresh_rate_limited", 10);
    }

    if record.current_token != token {
        tracing::debug!(session_id = %session_id, "refresh within rotation grace: no re-rotation");
        return refresh_ok(&state, jar, &record.current_token, record.expires_at, now);
    }

    let new_token = match csprng_token() {
        Ok(token) => token,
        Err(e) => return internal_problem("csprng", &e),
    };
    let new_expires_at = (now + state.cfg.session_ttl_seconds).min(record.absolute_expires_at);
    let rotated = match state
        .sessions
        .rotate_session(
            &session_id,
            &record,
            &token,
            &new_token,
            new_expires_at,
            state.cfg.refresh_grace_ms,
        )
        .await
    {
        Ok(rotated) => rotated,
        Err(e) => return internal_problem("rotate_session", &e),
    };
    if !rotated {
        tracing::debug!(session_id = %session_id, "refresh lost the rotation CAS: answering grace path");
        return match state.sessions.load_session(&session_id).await {
            Ok(Some(current)) => {
                refresh_ok(&state, jar, &current.current_token, current.expires_at, now)
            }
            Ok(None) => unauthenticated_clear_cookie(jar),
            Err(e) => internal_problem("session_store", &e),
        };
    }
    let converged = tokio::time::timeout(
        std::time::Duration::from_secs(ROLES_CONVERGE_BUDGET_SECS),
        state
            .resolver
            .active_roles(&record.person_id, &record.tenant_id),
    )
    .await
    .unwrap_or_else(|_| Err(anyhow::anyhow!("roles re-fetch exceeded its budget")));

    match converged {
        Ok(fetched) => {
            let roles = effective_roles(Some(fetched), &state.cfg.default_roles);
            if roles != record.roles
                && let Err(e) = state
                    .sessions
                    .update_session_roles(&session_id, &roles)
                    .await
            {
                tracing::warn!(error = %e, session_id = %session_id, "refresh: storing re-fetched roles failed");
            }
        }
        Err(e) => {
            tracing::warn!(
                error = format!("{e:#}"),
                session_id = %session_id,
                "refresh: roles re-fetch failed; keeping the session's current roles"
            );
        }
    }

    tracing::debug!(session_id = %session_id, expires_at = new_expires_at, "session refreshed (credential rotated)");
    emit_session_audit(
        &state,
        Action::SessionRefresh,
        &record,
        &session_id,
        &headers,
        serde_json::json!({ "expires_at": new_expires_at }),
    );
    refresh_ok(&state, jar, &new_token, new_expires_at, now)
}

async fn revoke_invalid_tenant_session(
    state: &AppState,
    jar: CookieJar,
    session_id: &str,
) -> Response {
    tracing::warn!(
        target: "audit",
        event = "refresh_denied_invalid_tenant",
        session_id = %session_id,
        "refresh denied: session tenant is not a UUID; session revoked"
    );
    if let Err(e) = state.sessions.revoke_session(session_id).await {
        return internal_problem("session_revoke", &e);
    }
    unauthenticated_clear_cookie(jar)
}

fn refresh_ok(
    state: &AppState,
    jar: CookieJar,
    token: &str,
    expires_at: u64,
    now: u64,
) -> Response {
    let body = serde_json::json!({
        "expires_at": expires_at,
        "refresh_at": refresh_at_for(&state.cfg, expires_at),
    })
    .to_string();
    let jar = jar.add(cookie::session_cookie(
        token,
        expires_at.saturating_sub(now),
    ));
    (jar, json_ok(body)).into_response()
}

pub async fn logout(
    Extension(state): Extension<Arc<AppState>>,
    jar: CookieJar,
    headers: axum::http::HeaderMap,
) -> Response {
    let mut rp_logout_url = serde_json::Value::Null;

    if let Some(token) = cookie::read(&jar)
        && let Ok(Some((session_id, record))) = state.sessions.resolve_by_token(&token).await
    {
        let _ = state.sessions.revoke_session(&session_id).await;
        tracing::info!(session_id = %session_id, "logout: session revoked");
        emit_session_audit(
            &state,
            Action::Logout,
            &record,
            &session_id,
            &headers,
            serde_json::json!({}),
        );
        if !record.id_token.is_empty()
            && let Some(oidc) = state.oidc.for_stored_issuer(&record.idp_iss)
            && let Some(url) = oidc
                .rp_logout_url(&record.id_token, state.cfg.default_return_to.as_str())
                .await
        {
            rp_logout_url = serde_json::Value::String(url);
        }
    }

    let body = serde_json::json!({ "rp_logout_url": rp_logout_url }).to_string();
    let jar = jar.add(cookie::clear_cookie());
    let resp = build_response(
        StatusCode::OK,
        vec![(CONTENT_TYPE.clone(), "application/json".to_owned())],
        Body::from(body),
    );
    (jar, resp).into_response()
}

pub async fn sessions_list(
    Extension(state): Extension<Arc<AppState>>,
    jar: CookieJar,
    headers: axum::http::HeaderMap,
) -> Response {
    let now = now_secs();
    let LiveSession {
        session_id: current_id,
        record,
        ..
    } = match resolve_live_session(&state, &jar, &request_host(&headers), now).await {
        Ok(live) => live,
        Err(no_session) => return no_session.response(),
    };

    let sessions = match state
        .sessions
        .list_user_sessions(&record.tenant_id, &record.person_id, now)
        .await
    {
        Ok(s) => s,
        Err(e) => return internal_problem("session_list", &e),
    };
    let items: Vec<serde_json::Value> = sessions
        .iter()
        .map(|(sid, r)| {
            serde_json::json!({
                "session_id": sid,
                "created_at": r.created_at,
                "expires_at": r.expires_at,
                "user_agent": r.user_agent,
                "ip": r.ip,
                "current": *sid == current_id,
            })
        })
        .collect();
    json_ok(serde_json::json!({ "sessions": items }).to_string())
}

pub async fn sessions_revoke_one(
    Extension(state): Extension<Arc<AppState>>,
    jar: CookieJar,
    headers: axum::http::HeaderMap,
    axum::extract::Path(target_id): axum::extract::Path<String>,
) -> Response {
    let Some(token) = cookie::read(&jar) else {
        return unauthenticated();
    };
    let (current_id, record) = match state.sessions.resolve_by_token(&token).await {
        Ok(Some(r)) => r,
        Ok(None) => return unauthenticated(),
        Err(e) => return internal_problem("session_store", &e),
    };
    if !on_own_host(&state, &request_host(&headers), &current_id, &record) {
        return unauthenticated();
    }

    let target = match state.sessions.load_session(&target_id).await {
        Ok(t) => t,
        Err(e) => return internal_problem("session_load", &e),
    };
    let owned = target.as_ref().is_some_and(|t| {
        t.person_id == record.person_id
            || t.impersonator
                .as_ref()
                .is_some_and(|impersonator| impersonator.person_id == record.person_id)
    });
    if !owned {
        return not_found(&target_id);
    }
    if let Err(e) = state.sessions.revoke_session(&target_id).await {
        return internal_problem("session_revoke", &e);
    }
    tracing::info!(
        target: "audit",
        event = "session_revoked",
        session_id = %target_id,
        person_id = %record.person_id,
        by = "self",
        "session revoked"
    );
    emit_session_audit(
        &state,
        Action::SessionRevoke,
        &record,
        &target_id,
        &headers,
        serde_json::json!({ "by": "self", "scope": "single" }),
    );

    let resp = json_ok(serde_json::json!({ "revoked": 1 }).to_string());
    if target_id == current_id {
        return (jar.add(cookie::clear_cookie()), resp).into_response();
    }
    resp
}

pub async fn sessions_revoke_all(
    Extension(state): Extension<Arc<AppState>>,
    jar: CookieJar,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(token) = cookie::read(&jar) else {
        return unauthenticated();
    };
    let (current_id, record) = match state.sessions.resolve_by_token(&token).await {
        Ok(Some(r)) => r,
        Ok(None) => return unauthenticated(),
        Err(e) => return internal_problem("session_store", &e),
    };
    if !on_own_host(&state, &request_host(&headers), &current_id, &record) {
        return unauthenticated();
    }

    let revoked = match state
        .sessions
        .revoke_user_sessions(&record.tenant_id, &record.person_id)
        .await
    {
        Ok(n) => n,
        Err(e) => return internal_problem("session_revoke_all", &e),
    };
    tracing::info!(
        target: "audit",
        event = "sessions_revoked_all",
        person_id = %record.person_id,
        revoked,
        by = "self",
        "all sessions revoked"
    );
    emit_session_audit(
        &state,
        Action::SessionRevoke,
        &record,
        &record.person_id,
        &headers,
        serde_json::json!({ "by": "self", "scope": "all", "revoked": revoked }),
    );
    let resp = json_ok(serde_json::json!({ "revoked": revoked }).to_string());
    (jar.add(cookie::clear_cookie()), resp).into_response()
}

pub async fn admin_revoke_user_sessions(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<toolkit_security::SecurityContext>,
    headers: axum::http::HeaderMap,
    axum::extract::Path(person_id): axum::extract::Path<Uuid>,
) -> Response {
    let allowed = ctx
        .token_scopes()
        .iter()
        .any(|scope| state.cfg.admin_revoke_roles.iter().any(|r| r == scope));
    if !allowed {
        tracing::warn!(
            target: "audit",
            event = "admin_session_revoke_denied",
            subject = %ctx.subject_id(),
            subject_type = ctx.subject_type().unwrap_or(""),
            person_id = %person_id,
            "admin session revoke denied: missing authorized role"
        );
        return SessionError::permission_denied()
            .with_reason("missing_authorized_role")
            .create()
            .into_response();
    }

    match state
        .authn_client
        .revoke_user_sessions(&ctx, &person_id.to_string())
        .await
    {
        Ok(revoked) => {
            tracing::info!(
                target: "audit",
                event = "sessions_revoked_all",
                person_id = %person_id,
                revoked,
                by = "admin",
                subject = %ctx.subject_id(),
                subject_type = ctx.subject_type().unwrap_or(""),
                "all sessions revoked (admin)"
            );
            state.audit.emit_for(&ctx, |tenant| {
                Event::new(
                    tenant,
                    Action::SessionRevoke,
                    Outcome::Success,
                    Actor::from_context(&ctx),
                    Target::new("session", person_id.to_string()),
                )
                .impersonator(insight_audit::Impersonator::from_context(&ctx))
                .request_id(&correlation_id(&headers))
                .details(serde_json::json!({
                    "by": "admin",
                    "scope": "all",
                    "revoked": revoked,
                    "subject_type": ctx.subject_type().unwrap_or(""),
                }))
            });
            json_ok(serde_json::json!({ "revoked": revoked }).to_string())
        }
        Err(e) => e.into_response(),
    }
}

#[derive(Debug, Deserialize)]
pub struct BackChannelForm {
    #[serde(default)]
    logout_token: Option<String>,
}

// Pedantic length lint: one linear validate → replay-guard → revoke flow.
#[allow(clippy::too_many_lines)]
pub async fn back_channel_logout(
    Extension(state): Extension<Arc<AppState>>,
    axum::extract::Form(form): axum::extract::Form<BackChannelForm>,
) -> Response {
    let Some(raw) = form.logout_token.as_deref().filter(|t| !t.is_empty()) else {
        return OidcError::invalid_argument()
            .with_field_violation("logout_token", "missing logout_token", "MISSING")
            .create()
            .into_response();
    };

    let Some(oidc) =
        crate::issuers::unverified_issuer(raw).and_then(|iss| state.oidc.for_issuer(&iss))
    else {
        tracing::warn!(
            target: "audit",
            event = "back_channel_denied_unknown_issuer",
            "back-channel: logout_token names no configured issuer"
        );
        return OidcError::invalid_argument()
            .with_field_violation("logout_token", "unknown issuer", "INVALID_LOGOUT_TOKEN")
            .create()
            .into_response();
    };

    let jwks = match oidc.idp_jwks().await {
        Ok(jwks) => jwks,
        Err(e) => {
            tracing::warn!(
                error = format!("{e:#}"),
                "back-channel: IdP JWKS unavailable"
            );
            return toolkit_canonical_errors::CanonicalError::service_unavailable()
                .with_detail("IdP JWKS unavailable")
                .create()
                .into_response();
        }
    };

    let now = now_secs();
    let cfg = &state.cfg;
    let claims = match crate::backchannel::validate_logout_token(
        &jwks,
        raw,
        oidc.issuer(),
        oidc.client_id(),
        now,
        cfg.backchannel_clock_skew_seconds,
        cfg.backchannel_token_max_age_seconds,
    ) {
        Ok(c) => c,
        Err(reason) => {
            tracing::warn!(reason, "back-channel: logout_token rejected");
            return OidcError::invalid_argument()
                .with_field_violation("logout_token", reason, "INVALID_LOGOUT_TOKEN")
                .create()
                .into_response();
        }
    };

    let ttl = crate::backchannel::replay_guard_ttl(
        claims.iat,
        now,
        cfg.backchannel_clock_skew_seconds,
        cfg.backchannel_token_max_age_seconds,
    );
    match state
        .sessions
        .guard_logout_jti(oidc.issuer(), &claims.jti, ttl)
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            tracing::info!(jti = %claims.jti, "back-channel: replayed logout_token (idempotent 200)");
            return no_content_ok();
        }
        Err(e) => return internal_problem("logout_jti_guard", &e),
    }

    let result = match &claims.sid {
        Some(idp_sid) => revoke_by_sid_index(&state, oidc.issuer(), idp_sid).await,
        None => match &claims.sub {
            Some(sub) => revoke_by_sub_fallback(&state, oidc.issuer(), sub).await,
            None => unreachable!("validator requires sub or sid"),
        },
    };
    match result {
        Ok(revoked) => {
            tracing::info!(
                target: "audit",
                event = "back_channel_logout",
                sid = claims.sid.as_deref().unwrap_or(""),
                sub = claims.sub.as_deref().unwrap_or(""),
                revoked = revoked.values().sum::<u64>(),
                "back-channel logout processed"
            );
            let session = claims.sid.as_ref().or(claims.sub.as_ref());
            for (tenant_id, count) in back_channel_audit_tenants(revoked, oidc.host_tenant()) {
                state.audit.emit_for(&tenant_id, |tenant| {
                    Event::new(
                        tenant,
                        Action::BackChannelLogout,
                        Outcome::Success,
                        Actor::idp(oidc.issuer()),
                        Target::new("session", session.cloned().unwrap_or_default()),
                    )
                    .details(serde_json::json!({
                        "revoked": count,
                        "sub_only_fallback": claims.sid.is_none(),
                    }))
                });
            }
            no_content_ok()
        }
        Err(e) => {
            if let Err(re) = state
                .sessions
                .release_logout_jti(oidc.issuer(), &claims.jti)
                .await
            {
                tracing::warn!(error = %re, "back-channel: failed to release jti guard after revoke error");
            }
            internal_problem("back_channel_revoke", &e)
        }
    }
}

/// Revoked session count per tenant id.
type RevokedByTenant = BTreeMap<String, u64>;

/// One audit event per tenant that lost a session. A tenant-bound issuer that revoked nothing still reports with its tenant.
fn back_channel_audit_tenants(
    revoked: RevokedByTenant,
    host_tenant: Option<Uuid>,
) -> RevokedByTenant {
    match host_tenant {
        Some(tenant) if revoked.is_empty() => RevokedByTenant::from([(tenant.to_string(), 0)]),
        Some(_) | None => revoked,
    }
}

async fn revoke_by_sid_index(
    state: &AppState,
    issuer: &str,
    idp_sid: &str,
) -> anyhow::Result<RevokedByTenant> {
    let session_ids = state.sessions.sessions_by_idp_sid(issuer, idp_sid).await?;
    let mut revoked = RevokedByTenant::new();
    for sid in &session_ids {
        if let Some(record) = state.sessions.take_session(sid).await? {
            *revoked.entry(record.tenant_id).or_default() += 1;
        }
    }
    Ok(revoked)
}

async fn revoke_by_sub_fallback(
    state: &AppState,
    issuer: &str,
    idp_sub: &str,
) -> anyhow::Result<RevokedByTenant> {
    let session_ids = state.sessions.sessions_by_idp_sub(issuer, idp_sub).await?;
    let mut persons: Vec<(String, String)> = Vec::new();
    for sid in &session_ids {
        if let Some(record) = state.sessions.load_session(sid).await? {
            let key = (record.tenant_id, record.person_id);
            if !persons.contains(&key) {
                persons.push(key);
            }
        }
    }
    let mut revoked = RevokedByTenant::new();
    for (tenant_id, person_id) in &persons {
        tracing::warn!(
            target: "audit",
            event = "back_channel_logout_sub_fallback",
            idp_sub,
            tenant_id = %tenant_id,
            person_id = %person_id,
            "back-channel logout_token carried no sid: revoking ALL sessions for this user in this tenant \
             (OIDC-compliant fallback — configure the IdP to emit sid to narrow the blast radius)"
        );
        let count = state
            .sessions
            .revoke_user_sessions(tenant_id, person_id)
            .await?;
        *revoked.entry(tenant_id.clone()).or_default() += count;
    }
    Ok(revoked)
}

/// OIDC Back-Channel Logout: the response must not be cached.
fn no_content_ok() -> Response {
    build_response(
        StatusCode::OK,
        vec![(CACHE_CONTROL.clone(), "no-store".to_owned())],
        Body::empty(),
    )
}

#[must_use]
pub fn cache_control_for(exp: u64, now: u64, authz_cache_max_age: u64) -> String {
    let travel_bound = exp
        .saturating_sub(now)
        .saturating_sub(JWT_TRAVEL_MARGIN_SECONDS);
    let max_age = authz_cache_max_age.min(travel_bound);
    if max_age == 0 {
        "no-store".to_owned()
    } else {
        format!("max-age={max_age}")
    }
}

fn refresh_at_for(cfg: &crate::config::AuthenticatorConfig, expires_at: u64) -> u64 {
    expires_at
        .saturating_sub(cfg.session_refresh_safety_margin_seconds)
        .saturating_add_signed(jitter_seconds(cfg.refresh_jitter_seconds / 2))
}

#[must_use]
pub fn sanitize_return_to(candidate: Option<&str>, default: &str, prefix: &str) -> String {
    candidate
        .filter(|p| is_safe_return_to(p, prefix))
        .unwrap_or(default)
        .to_owned()
}

fn is_mcp_oauth_return(value: &str) -> bool {
    let Some(request_id) = value.strip_prefix("/auth/oauth/authorize?request_id=") else {
        return false;
    };
    (32..=256).contains(&request_id.len())
        && request_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// `\`, `%5c`, `%2e`, `%2f`, and a literal `..` path segment are rejected: the
/// WHATWG URL parser turns them into `/` or `..` *after* this check
/// (`/\host`, `/app/%2e%2e/admin`).
fn is_safe_return_to(p: &str, prefix: &str) -> bool {
    if !p.starts_with('/') || p.starts_with("//") || p.starts_with("/\\") {
        return false;
    }

    let path = p.split(['?', '#']).next().unwrap_or(p).to_ascii_lowercase();
    if ["\\", "%5c", "%2e", "%2f"]
        .iter()
        .any(|bad| path.contains(bad))
    {
        return false;
    }
    if path.split('/').any(|seg| seg == "..") {
        return false;
    }

    prefix.is_empty() || p.starts_with(prefix)
}

#[must_use]
pub fn sanitize_override_email(candidate: &str) -> String {
    sanitize_for_log(candidate.trim(), MAX_EMAIL_CHARS)
}

pub(super) fn sanitize_for_log(value: &str, max_chars: usize) -> String {
    value
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect()
}

fn now_secs() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp()).unwrap_or(0)
}

fn csprng_token() -> anyhow::Result<String> {
    let mut raw = [0u8; 32];
    toolkit_security::crypto::rng::fill(&mut raw).context("crypto rng")?;
    Ok(B64.encode(raw))
}

fn jitter_seconds(window: u64) -> i64 {
    if window == 0 {
        return 0;
    }
    let w = i64::try_from(window).unwrap_or(0);
    rand::RngExt::random_range(&mut rand::rng(), -w..=w)
}

fn jwt_tenant(jwt: &str) -> Option<Uuid> {
    let payload = crate::oidc::unverified_jwt_payload(jwt)?;
    Uuid::parse_str(payload.get("tenant_id")?.as_str()?).ok()
}

fn jwt_exp(jwt: &str) -> Option<u64> {
    crate::oidc::unverified_jwt_payload(jwt)?
        .get("exp")?
        .as_u64()
}

pub(crate) fn build_response(
    status: StatusCode,
    headers: Vec<(HeaderName, String)>,
    body: Body,
) -> Response {
    let mut resp = Response::new(body);
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    for (name, value) in headers {
        if let Ok(v) = HeaderValue::from_str(&value) {
            h.append(name, v);
        }
    }
    resp
}

fn json_ok(body: String) -> Response {
    build_response(
        StatusCode::OK,
        vec![(CONTENT_TYPE.clone(), "application/json".to_owned())],
        Body::from(body),
    )
}

pub(super) fn unauthenticated() -> Response {
    build_response(
        StatusCode::UNAUTHORIZED,
        vec![
            (CONTENT_TYPE.clone(), "application/json".to_owned()),
            (CACHE_CONTROL.clone(), "no-store".to_owned()),
        ],
        Body::from(r#"{"error":"unauthenticated"}"#),
    )
}

async fn rate_limit_or_open(
    state: &AppState,
    class: &str,
    key: &str,
    spec: crate::ratelimit::BucketSpec,
) -> bool {
    match state
        .sessions
        .rate_limit_take(class, key, spec, now_secs())
        .await
    {
        Ok(allowed) => {
            if !allowed {
                tracing::warn!(class, "layer-2 rate limit tripped");
            }
            allowed
        }
        Err(e) => {
            tracing::warn!(class, error = %e, "rate limiter unavailable: failing open");
            true
        }
    }
}

fn too_many_requests(subject: &str, retry_after_seconds: u64) -> Response {
    SessionError::resource_exhausted("rate limited")
        .with_quota_violation(subject, "too many requests")
        .with_quota_violation_retry_after_seconds(retry_after_seconds)
        .create()
        .into_response()
}

fn not_found(resource: &str) -> Response {
    SessionError::not_found("session not found")
        .with_resource(resource)
        .create()
        .into_response()
}

fn unauthenticated_clear_cookie(jar: CookieJar) -> Response {
    let jar = jar.add(cookie::clear_cookie());
    (jar, unauthenticated()).into_response()
}

pub(super) fn internal_problem(context: &str, err: &anyhow::Error) -> Response {
    // `?` (Debug) logs the full anyhow chain; Display (`%`) shows only the outer context.
    tracing::error!(context, error = ?err, "authenticator internal error");
    toolkit_canonical_errors::CanonicalError::internal(format!("{context}: {err}"))
        .create()
        .into_response()
}

#[cfg(test)]
#[path = "tenant_isolation_tests.rs"]
mod tenant_isolation_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn only_an_admin_may_view_as_another_person() {
        for (case, roles, expected) in [
            ("admin", vec!["user", "admin"], true),
            ("user only", vec!["user"], false),
            ("no grants", vec![], false),
            ("similar name", vec!["admins", "Admin"], false),
        ] {
            let roles: Vec<String> = roles.into_iter().map(str::to_owned).collect();
            assert_eq!(may_view_as(&roles), expected, "wrong answer for: {case}");
        }
    }

    #[test]
    fn only_an_owner_may_view_as_an_owner() {
        let roles =
            |names: &[&str]| -> Vec<String> { names.iter().map(|&name| name.to_owned()).collect() };
        for (case, caller, target, expected) in [
            ("an admin as a member", roles(&["admin"]), roles(&[]), true),
            (
                "an admin as an admin",
                roles(&["admin"]),
                roles(&["admin"]),
                true,
            ),
            (
                "an admin as an owner",
                roles(&["admin"]),
                roles(&["admin", "owner"]),
                false,
            ),
            (
                "an owner as an owner",
                roles(&["admin", "owner"]),
                roles(&["admin", "owner"]),
                true,
            ),
        ] {
            assert_eq!(
                may_view_as_target(&caller, &target),
                expected,
                "wrong answer for: {case}"
            );
        }
    }

    #[test]
    fn identity_grants_win_and_everything_else_is_the_default_roles() {
        let defaults = vec!["user".to_owned()];
        for (case, fetched, expected) in [
            (
                "grants win",
                Some(vec!["admin".to_owned(), "auditor".to_owned()]),
                vec!["admin".to_owned(), "auditor".to_owned()],
            ),
            ("no grants falls back", Some(vec![]), defaults.clone()),
            ("no answer falls back", None, defaults.clone()),
        ] {
            assert_eq!(
                effective_roles(fetched, &defaults),
                expected,
                "wrong roles for: {case}"
            );
        }
    }

    #[test]
    fn client_ip_is_the_gateway_authored_hop_not_a_caller_supplied_one() {
        for (case, xff, expected) in [
            ("gateway-authored single hop", "203.0.113.7", "203.0.113.7"),
            (
                "caller-supplied prefix ignored",
                "9.9.9.9, 203.0.113.7",
                "203.0.113.7",
            ),
            (
                "spaces around hops",
                " 9.9.9.9 , 203.0.113.7 ",
                "203.0.113.7",
            ),
            ("absent header", "", ""),
        ] {
            let mut headers = axum::http::HeaderMap::new();
            headers.insert("x-forwarded-for", xff.parse().unwrap());

            assert_eq!(
                ClientInfo::from_headers(&headers).ip,
                expected,
                "wrong client ip for: {case}"
            );
        }
    }

    #[test]
    fn cache_control_keeps_60s_travel_margin() {
        assert_eq!(cache_control_for(1_000 + 300, 1_000, 30), "max-age=30");
    }

    #[test]
    fn cache_control_shrinks_near_reissue() {
        assert_eq!(cache_control_for(1_000 + 80, 1_000, 30), "max-age=20");
    }

    #[test]
    fn cache_control_no_store_within_travel_margin() {
        assert_eq!(cache_control_for(1_000 + 60, 1_000, 30), "no-store");
        assert_eq!(cache_control_for(1_000 + 45, 1_000, 30), "no-store");
    }

    #[test]
    fn cache_control_disabled_is_no_store() {
        assert_eq!(cache_control_for(1_000 + 300, 1_000, 0), "no-store");
    }

    #[test]
    fn return_to_accepts_site_relative_paths() {
        assert_eq!(
            sanitize_return_to(Some("/dashboard"), "/", ""),
            "/dashboard"
        );
    }

    #[test]
    fn return_to_prefix_admits_only_matching_paths() {
        assert_eq!(
            sanitize_return_to(Some("/app/widget-1/"), "/", "/app/"),
            "/app/widget-1/"
        );
        assert_eq!(sanitize_return_to(Some("/dashboard"), "/", "/app/"), "/");
        assert_eq!(sanitize_return_to(Some("/app/../admin"), "/", "/app/"), "/");
        assert_eq!(
            sanitize_return_to(Some("//evil.example"), "/", "/app/"),
            "/"
        );
        assert_eq!(sanitize_return_to(None, "/", "/app/"), "/");
    }

    #[test]
    fn return_to_rejects_percent_encoded_traversal_out_of_prefix() {
        for encoded in [
            "/app/%2e%2e/admin",
            "/app/%2E%2E/admin",
            "/app/%2e%2e%2fadmin",
        ] {
            assert_eq!(
                sanitize_return_to(Some(encoded), "/", "/app/"),
                "/",
                "should reject: {encoded:?}"
            );
        }
    }

    #[test]
    fn return_to_rejects_backslash_open_redirect() {
        for evil in ["/\\evil.example", "/%5cevil.example", "/%5Cevil.example"] {
            assert_eq!(
                sanitize_return_to(Some(evil), "/", ""),
                "/",
                "should reject: {evil:?}"
            );
        }
    }

    #[test]
    fn override_email_strips_control_chars_and_caps_length() {
        assert_eq!(
            sanitize_override_email("  bob@example.com\r\nforged=line  "),
            "bob@example.comforged=line"
        );
        assert_eq!(sanitize_override_email("a\u{1b}[31mred"), "a[31mred");
        assert_eq!(sanitize_override_email(&"x".repeat(300)).len(), 254);
    }

    #[test]
    fn return_to_rejects_open_redirects() {
        assert_eq!(sanitize_return_to(Some("//evil.example"), "/", ""), "/");
        assert_eq!(
            sanitize_return_to(Some("https://evil.example"), "/", ""),
            "/"
        );
        assert_eq!(sanitize_return_to(None, "/home", ""), "/home");
    }

    #[test]
    fn refresh_at_stays_inside_the_jitter_window() {
        let cfg = crate::config::AuthenticatorConfig::default();
        let expires_at = 10_000;
        for _ in 0..200 {
            let at = refresh_at_for(&cfg, expires_at);
            assert!((expires_at - 150..=expires_at - 30).contains(&at), "{at}");
        }
    }

    #[test]
    fn jwt_tenant_reads_only_a_uuid_tenant_claim() {
        let tenant = Uuid::from_u128(0xA);
        let cases = [
            (format!(r#"{{"tenant_id":"{tenant}"}}"#), Some(tenant)),
            (r#"{"tenant_id":"not-a-uuid"}"#.to_owned(), None),
            (r#"{"tenant_id":42}"#.to_owned(), None),
            ("{}".to_owned(), None),
        ];
        for (payload, expected) in cases {
            let token = format!("aGVhZGVy.{}.c2ln", B64.encode(payload.as_bytes()));
            assert_eq!(jwt_tenant(&token), expected, "payload: {payload}");
        }
    }

    #[test]
    fn jwt_exp_reads_payload_without_verification() {
        let payload = B64.encode(br#"{"exp":4000000000}"#);
        let token = format!("aGVhZGVy.{payload}.c2ln");
        assert_eq!(jwt_exp(&token), Some(4_000_000_000));
    }

    fn site_path(path: &str) -> SiteRelativePath {
        SiteRelativePath::try_from(path.to_owned()).unwrap()
    }

    fn location_of(resp: &Response) -> String {
        resp.headers()
            .get(LOCATION)
            .and_then(|h| h.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    }

    #[test]
    fn login_error_redirect_bounces_into_the_spa() {
        let resp = login_error_redirect(&site_path("/"), LoginError::StateExpired);
        assert_eq!(resp.status(), StatusCode::FOUND);
        assert_eq!(location_of(&resp), "/?auth_error=state_expired");
    }

    #[test]
    fn login_error_redirect_appends_to_an_existing_query() {
        let resp = login_error_redirect(&site_path("/app?tab=home"), LoginError::AccessDenied);
        assert_eq!(location_of(&resp), "/app?tab=home&auth_error=access_denied");
    }
}
