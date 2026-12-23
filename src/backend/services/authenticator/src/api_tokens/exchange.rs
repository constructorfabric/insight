use std::time::Duration;

use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::CACHE_CONTROL;
use axum::response::Response;
use chrono::{DateTime, Utc};
use insight_audit::{Action, Actor, Emitter, Event, Outcome, Target, TenantId};
use sea_orm::DatabaseConnection;
use secrecy::{ExposeSecret as _, SecretString};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::api::has_admin_role;
use super::scope::TokenScope;
use super::{Owner, TokenHash, TokenHolder, presented_key_id, store};
use crate::api::handlers::{X_GATEWAY_JWT, X_GATEWAY_TENANT, build_response, cache_control_for};
use crate::config::{AuthenticatorConfig, IdpConfig};
use crate::host_binding::HostTenant;
use crate::identity::PersonResolver;
use crate::jwt::{GatewayClaims, KeyStore};
use crate::mcp_oauth::{
    McpAccess, McpResource, mcp_access_claims, origin_for_host, personal_token_resource,
};

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(2);
// INVARIANT: a revoked token stops working within this many seconds; the UI and the docs state the same delay.
pub(crate) const GRANT_CACHE_MAX_AGE_SECS: u64 = 5;
const SQL_API_ROLE: &str = "sql_api";
const SUB_TYPE: &str = "api_token";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Audience {
    Gateway,
    Mcp(&'static McpResource),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Asked {
    pub(crate) audience: Audience,
    pub(crate) scope: TokenScope,
}

impl Asked {
    pub(crate) fn parse(
        resource: Option<&str>,
        scope: Option<&str>,
        mcp_origin: &str,
    ) -> Option<Self> {
        let scope = scope.map(TokenScope::parse);
        match resource {
            None => {
                let scope = scope.unwrap_or(Some(TokenScope::SqlRead))?;
                gateway_scope(scope).then_some(Self {
                    audience: Audience::Gateway,
                    scope,
                })
            }
            Some(path) => {
                let resource = personal_token_resource(mcp_origin, path)?;
                let scope = scope.unwrap_or(Some(TokenScope::V3Mcp))?;
                (scope == TokenScope::V3Mcp).then_some(Self {
                    audience: Audience::Mcp(resource),
                    scope,
                })
            }
        }
    }
}

fn gateway_scope(scope: TokenScope) -> bool {
    match scope {
        TokenScope::SqlRead | TokenScope::V3Api | TokenScope::V3DataWrite => true,
        TokenScope::V3Mcp => false,
    }
}

pub(crate) struct ExchangeEnv<'a> {
    pub(crate) db: &'a DatabaseConnection,
    pub(crate) slots: &'a Semaphore,
    pub(crate) keystore: &'a KeyStore,
    pub(crate) cfg: &'a AuthenticatorConfig,
    pub(crate) resolver: &'a dyn PersonResolver,
    pub(crate) audit: &'a Emitter,
    pub(crate) correlation_id: &'a str,
    pub(crate) request_host: &'a str,
    pub(crate) host_tenant: HostTenant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rejected {
    Unauthenticated,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    Unauthenticated,
    MissingScope,
    Unavailable,
}

impl From<Rejected> for Refusal {
    fn from(rejected: Rejected) -> Self {
        match rejected {
            Rejected::Unauthenticated => Self::Unauthenticated,
            Rejected::Unavailable => Self::Unavailable,
        }
    }
}

struct Exchanged {
    jwt: String,
    exp: u64,
    tenant_id: Uuid,
}

pub(crate) async fn respond(
    env: &ExchangeEnv<'_>,
    authorization: Option<&str>,
    asked: Asked,
    now: DateTime<Utc>,
) -> Response {
    match exchange(env, authorization, asked, now).await {
        Ok(exchanged) => build_response(
            StatusCode::OK,
            vec![
                (X_GATEWAY_JWT.clone(), format!("Bearer {}", exchanged.jwt)),
                (X_GATEWAY_TENANT.clone(), exchanged.tenant_id.to_string()),
                (
                    CACHE_CONTROL.clone(),
                    cache_control_for(
                        exchanged.exp,
                        seconds(now),
                        env.cfg
                            .authz_cache_max_age_seconds
                            .min(GRANT_CACHE_MAX_AGE_SECS),
                    ),
                ),
            ],
            Body::empty(),
        ),
        Err(Refusal::Unauthenticated) => refusal(StatusCode::UNAUTHORIZED),
        Err(Refusal::MissingScope) => refusal(StatusCode::FORBIDDEN),
        Err(Refusal::Unavailable) => refusal(StatusCode::SERVICE_UNAVAILABLE),
    }
}

fn refusal(status: StatusCode) -> Response {
    build_response(
        status,
        vec![(CACHE_CONTROL.clone(), "no-store".to_owned())],
        Body::empty(),
    )
}

async fn exchange(
    env: &ExchangeEnv<'_>,
    authorization: Option<&str>,
    asked: Asked,
    now: DateTime<Utc>,
) -> Result<Exchanged, Refusal> {
    let holder = authenticate(
        env.db,
        env.slots,
        env.resolver,
        &env.cfg.idp,
        authorization,
        now,
    )
    .await?;
    if let Err(denial) = env.host_tenant.admits(&holder.tenant_id.to_string()) {
        tracing::warn!(
            target: "audit",
            event = "api_token_denied_other_host",
            reason = denial.reason(),
            token_id = %holder.token_id,
            tenant_id = %holder.tenant_id,
            "API token refused: the request Host does not belong to the tenant of the token."
        );
        return Err(Refusal::Unauthenticated);
    }
    if !holder.scopes.holds(asked.scope) {
        tracing::info!(
            token_id = %holder.token_id,
            scope = asked.scope.as_str(),
            "API token exchange refused: the token does not hold the scope the route needs"
        );
        return Err(Refusal::MissingScope);
    }

    let claims = claims_for(env, &holder, asked.audience, seconds(now))?;
    let exp = claims.exp;
    let tenant_id = claims.tenant_id;
    let jwt = env.keystore.sign(&claims).map_err(|error| {
        tracing::warn!(error = ?error, "API token exchange refused: JWT signing failed");
        Refusal::Unavailable
    })?;

    match asked.audience {
        Audience::Gateway => {
            tracing::debug!(person_id = %holder.person_id, "personal API token exchanged");
        }
        Audience::Mcp(_) => env.audit.emit_for(holder.tenant_id, |tenant| {
            mcp_token_audit(tenant, &holder, &claims, env.correlation_id)
        }),
    }
    Ok(Exchanged {
        jwt,
        exp,
        tenant_id,
    })
}

fn mcp_token_audit(
    tenant: TenantId,
    holder: &TokenHolder,
    claims: &GatewayClaims,
    correlation_id: &str,
) -> Event {
    tracing::info!(
        target: "audit",
        event = Action::McpTokenIssued.as_str(),
        token_id = %holder.token_id,
        person_id = %holder.person_id,
        resource = %claims.aud,
        "personal API token exchanged for an MCP access token"
    );
    Event::new(
        tenant,
        Action::McpTokenIssued,
        Outcome::Success,
        Actor::person(holder.person_id.to_string()),
        Target::new("api_token", holder.token_id.to_string()),
    )
    .request_id(correlation_id)
    .details(serde_json::json!({ "resource": claims.aud }))
}

fn claims_for(
    env: &ExchangeEnv<'_>,
    holder: &TokenHolder,
    audience: Audience,
    iat: u64,
) -> Result<GatewayClaims, Refusal> {
    let cfg = env.cfg;
    let expires_at = seconds(holder.expires_at);
    let Audience::Mcp(resource) = audience else {
        return Ok(GatewayClaims {
            sub: holder.person_id.to_string(),
            tenant_id: holder.tenant_id,
            roles: gateway_roles(holder),
            sub_type: SUB_TYPE.to_owned(),
            sid: holder.token_id.to_string(),
            iss: cfg.gateway_issuer.clone(),
            aud: cfg.jwt_audience.clone(),
            scope: Some(holder.scopes.to_column()),
            iat,
            exp: (iat + cfg.jwt_ttl_seconds).min(expires_at),
            jti: Uuid::now_v7().to_string(),
            act: None,
        });
    };

    if !cfg.mcp_oauth.enabled {
        tracing::warn!(
            resource = resource.path,
            "API token exchange refused: MCP is not enabled, so the resource has no audience"
        );
        return Err(Refusal::Unavailable);
    }
    let issuer = cfg.mcp_oauth.public_url.trim_end_matches('/');
    let Some(origin) = origin_for_host(&cfg.mcp_oauth.public_url, env.request_host) else {
        return Err(Refusal::Unauthenticated);
    };
    let person_id = holder.person_id.to_string();
    let sid = holder.token_id.to_string();
    let url = resource.url(&origin);
    let scope = mcp_scope(resource, holder);
    let access = McpAccess {
        person_id: &person_id,
        tenant_id: holder.tenant_id,
        sub_type: SUB_TYPE,
        sid: &sid,
        resource: &url,
        scope: &scope,
    };
    mcp_access_claims(
        &access,
        issuer,
        cfg.mcp_oauth.access_token_ttl_seconds,
        iat,
        expires_at,
    )
    .ok_or(Refusal::Unauthenticated)
}

// INVARIANT: services read `token_scopes` from `roles`, so the token scopes ride there too.
fn gateway_roles(holder: &TokenHolder) -> Vec<String> {
    std::iter::once(SQL_API_ROLE)
        .chain(holder.scopes.names())
        .map(str::to_owned)
        .collect()
}

fn mcp_scope(resource: &McpResource, holder: &TokenHolder) -> String {
    if holder.scopes.holds(TokenScope::V3DataWrite) {
        return format!("{} {}", resource.scope, TokenScope::V3DataWrite.as_str());
    }
    resource.scope.to_owned()
}

pub(crate) async fn authenticate(
    db: &DatabaseConnection,
    slots: &Semaphore,
    resolver: &dyn PersonResolver,
    idp: &IdpConfig,
    authorization: Option<&str>,
    now: DateTime<Utc>,
) -> Result<TokenHolder, Rejected> {
    let token = authorization
        .and_then(bearer_token)
        .ok_or(Rejected::Unauthenticated)?;
    let key_id = presented_key_id(token).ok_or(Rejected::Unauthenticated)?;

    let deadline = tokio::time::Instant::now() + LOOKUP_TIMEOUT;
    let Ok(Ok(_slot)) = tokio::time::timeout_at(deadline, slots.acquire()).await else {
        tracing::warn!(
            timeout_ms = LOOKUP_TIMEOUT.as_millis(),
            "API token exchange refused: no lookup slot freed in time"
        );
        return Err(Rejected::Unavailable);
    };

    let stored = match tokio::time::timeout_at(deadline, store::holder(db, key_id, now)).await {
        Ok(Ok(Some(stored))) => stored,
        Ok(Ok(None)) => return Err(Rejected::Unauthenticated),
        Ok(Err(error)) => {
            tracing::warn!(%error, "API token exchange refused: MariaDB lookup failed");
            return Err(Rejected::Unavailable);
        }
        Err(_) => {
            tracing::warn!(
                timeout_ms = LOOKUP_TIMEOUT.as_millis(),
                "API token exchange refused: MariaDB lookup passed its time bound"
            );
            return Err(Rejected::Unavailable);
        }
    };

    if !secret_matches(token, key_id, &stored.hash, deadline).await? {
        tracing::warn!(%key_id, "API token exchange refused: the secret does not match the stored hash");
        return Err(Rejected::Unauthenticated);
    }
    let holder = stored.holder;
    if idp.is_suspended(holder.tenant_id) {
        tracing::warn!(
            target: "audit",
            event = "api_token_denied_tenant_suspended",
            token_id = %holder.token_id,
            tenant_id = %holder.tenant_id,
            "API token refused: the tenant is suspended"
        );
        return Err(Rejected::Unauthenticated);
    }

    require_admin_owner(resolver, &holder, deadline).await?;
    Ok(holder)
}

async fn secret_matches(
    token: &str,
    key_id: Uuid,
    stored: &[u8],
    deadline: tokio::time::Instant,
) -> Result<bool, Rejected> {
    let presented = SecretString::from(token.to_owned());
    let derive =
        tokio::task::spawn_blocking(move || TokenHash::derive(key_id, presented.expose_secret()));
    match tokio::time::timeout_at(deadline, derive).await {
        Ok(Ok(hash)) => Ok(hash.matches(stored)),
        Ok(Err(error)) => {
            tracing::error!(%error, "API token exchange refused: the hash task stopped");
            Err(Rejected::Unavailable)
        }
        Err(_) => {
            tracing::warn!(
                timeout_ms = LOOKUP_TIMEOUT.as_millis(),
                "API token exchange refused: the hash passed its time bound"
            );
            Err(Rejected::Unavailable)
        }
    }
}

async fn require_admin_owner(
    resolver: &dyn PersonResolver,
    holder: &TokenHolder,
    deadline: tokio::time::Instant,
) -> Result<(), Rejected> {
    let owner = Owner {
        tenant_id: holder.tenant_id,
        person_id: holder.person_id,
    };
    let check = has_admin_role(resolver, owner);
    match tokio::time::timeout_at(deadline, check).await {
        Ok(Ok(true)) => Ok(()),
        Ok(Ok(false)) => {
            tracing::info!(
                token_id = %holder.token_id,
                person_id = %holder.person_id,
                "API token exchange refused: the owner has no admin role in the tenant"
            );
            Err(Rejected::Unauthenticated)
        }
        Ok(Err(error)) => {
            tracing::warn!(%error, "API token exchange refused: the admin role check failed");
            Err(Rejected::Unavailable)
        }
        Err(_) => {
            tracing::warn!(
                timeout_ms = LOOKUP_TIMEOUT.as_millis(),
                "API token exchange refused: the admin role check passed its time bound"
            );
            Err(Rejected::Unavailable)
        }
    }
}

fn bearer_token(authorization: &str) -> Option<&str> {
    let (scheme, token) = authorization.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then_some(token)
}

fn seconds(at: DateTime<Utc>) -> u64 {
    u64::try_from(at.timestamp()).unwrap_or(0)
}
