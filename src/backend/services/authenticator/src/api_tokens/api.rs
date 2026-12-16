use std::sync::Arc;

use axum::Json;
use axum::extract::{Extension, Path, Query};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use chrono::{DateTime, SecondsFormat, SubsecRound as _, Utc};
use insight_audit::{Action, Actor, Event, Outcome, Target, TenantId};
use sea_orm::{DatabaseConnection, DbErr};
use secrecy::ExposeSecret as _;
use serde::{Deserialize, Serialize};
use toolkit::api::odata::ODataParams;
use toolkit_canonical_errors::CanonicalError;
use toolkit_odata::{ODataLimits, Page as ResultPage, PageInfo};
use toolkit_security::SecurityContext;
use toolkit_security::crypto::CryptoError;
use uuid::Uuid;

use super::entity::api_tokens;
use super::scope::{TokenScope, TokenScopes};
use super::store::{self, NewToken, Page, Revoked};
use super::{Owner, PageCursor, RevokeReason, TokenLabel, TokenLifetime, mint};
use crate::api::AppState;
use crate::api::error::ApiTokenError;
use crate::api::handlers::correlation_id;

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ApiTokenRequest {
    pub label: String,
    #[schema(minimum = 1, maximum = 365)]
    pub lifetime_days: i64,
    #[schema(value_type = Vec<TokenScope>, min_items = 1)]
    pub scopes: Vec<String>,
}
impl toolkit::api::api_dto::RequestApiDto for ApiTokenRequest {}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RevokeApiTokenRequest {
    pub reason: RevokeReason,
}
impl toolkit::api::api_dto::RequestApiDto for RevokeApiTokenRequest {}

#[derive(Serialize, utoipa::ToSchema)]
pub struct CreatedApiToken {
    pub token_id: String,
    /// Shown in this response only; the service keeps its hash.
    pub token: String,
    pub label: String,
    pub hint: String,
    #[schema(value_type = Vec<TokenScope>)]
    pub scopes: Vec<String>,
    pub created_at: String,
    pub expires_at: String,
}
impl toolkit::api::api_dto::ResponseApiDto for CreatedApiToken {}

impl std::fmt::Debug for CreatedApiToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CreatedApiToken")
            .field("token_id", &self.token_id)
            .field("label", &self.label)
            .field("hint", &self.hint)
            .field("scopes", &self.scopes)
            .field("created_at", &self.created_at)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ApiTokenEntry {
    pub token_id: String,
    pub label: String,
    pub hint: String,
    #[schema(value_type = Vec<TokenScope>)]
    pub scopes: Vec<String>,
    pub created_at: String,
    pub expires_at: String,
}
impl toolkit::api::api_dto::ResponseApiDto for ApiTokenEntry {}

pub async fn list_api_tokens(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Query(query): Query<ODataParams>,
) -> Result<impl IntoResponse, CanonicalError> {
    let db = authorize(&state, &ctx).await?;
    let page = page_of(&query)?;

    let (rows, next) = store::list(db, owner(&ctx), page)
        .await
        .map_err(|error| store_failed("list", &error))?;

    Ok(Json(ResultPage {
        items: rows.into_iter().map(entry).collect(),
        page_info: PageInfo {
            next_cursor: next.map(PageCursor::encode),
            prev_cursor: None,
            limit: page.limit,
        },
    }))
}

pub async fn get_api_token(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Path(token_id): Path<Uuid>,
) -> Result<impl IntoResponse, CanonicalError> {
    let db = authorize(&state, &ctx).await?;

    let row = store::get(db, owner(&ctx), token_id)
        .await
        .map_err(|error| store_failed("get", &error))?
        .ok_or_else(|| not_found(token_id))?;

    Ok(Json(entry(row)))
}

pub async fn create_api_token(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    headers: HeaderMap,
    Json(req): Json<ApiTokenRequest>,
) -> Result<impl IntoResponse, CanonicalError> {
    let db = authorize(&state, &ctx).await?;
    let label = TokenLabel::parse(&req.label)
        .map_err(|rejected| violation("label", &rejected.to_string()))?;
    let lifetime = TokenLifetime::parse(req.lifetime_days)
        .map_err(|rejected| violation("lifetime_days", &rejected.to_string()))?;
    let scopes = TokenScopes::parse(&req.scopes)
        .map_err(|rejected| violation("scopes", &rejected.to_string()))?;

    let minted = tokio::task::spawn_blocking(mint)
        .await
        .map_err(|error| {
            tracing::error!(%error, "API token mint task stopped. The request returns 500.");
            CanonicalError::internal("failed to create the token").create()
        })?
        .map_err(mint_failed)?;
    let created_at = Utc::now().trunc_subsecs(0);
    let expires_at = lifetime.expiry_from(created_at);
    let new = NewToken {
        token_id: minted.token_id,
        owner: owner(&ctx),
        label: &label,
        hint: &minted.hint,
        scopes: &scopes,
        hash: &minted.hash,
        created_at,
        expires_at,
    };

    store::insert(db, new)
        .await
        .map_err(|error| store_failed("create", &error))?;
    record(
        &state,
        &ctx,
        &headers,
        Action::ApiTokenCreated,
        minted.token_id,
        serde_json::json!({ "scopes": scope_names(&scopes) }),
    );

    Ok((
        StatusCode::CREATED,
        Json(CreatedApiToken {
            token_id: minted.token_id.to_string(),
            token: minted.token.expose_secret().to_owned(),
            label: label.as_str().to_owned(),
            hint: minted.hint,
            scopes: scope_names(&scopes),
            created_at: timestamp(created_at),
            expires_at: timestamp(expires_at),
        }),
    ))
}

pub async fn revoke_api_token(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    headers: HeaderMap,
    Path(token_id): Path<Uuid>,
    Json(req): Json<RevokeApiTokenRequest>,
) -> Result<impl IntoResponse, CanonicalError> {
    let db = authorize(&state, &ctx).await?;

    let revoked = store::revoke(db, owner(&ctx), token_id)
        .await
        .map_err(|error| store_failed("revoke", &error))?;
    match revoked {
        Revoked::Deleted => {}
        Revoked::NotFound => return Ok(StatusCode::NO_CONTENT),
    }
    let details = serde_json::json!({ "reason": req.reason.as_str() });
    record(
        &state,
        &ctx,
        &headers,
        Action::ApiTokenRevoked,
        token_id,
        details,
    );

    Ok(StatusCode::NO_CONTENT)
}

fn owner(ctx: &SecurityContext) -> Owner {
    Owner {
        tenant_id: ctx.subject_tenant_id(),
        person_id: ctx.subject_id(),
    }
}

fn page_of(query: &ODataParams) -> Result<Page, CanonicalError> {
    for (option, given) in [
        ("$filter", query.filter.is_some()),
        ("$orderby", query.orderby.is_some()),
        ("$select", query.select.is_some()),
    ] {
        if given {
            return Err(violation(option, "this list does not support the option"));
        }
    }

    let limits = ODataLimits::default();
    let max_top = u64::try_from(limits.max_top).unwrap_or(u64::MAX);
    let limit = query.limit.unwrap_or(max_top);
    let within = usize::try_from(limit).is_ok_and(|top| limits.validate_top(top).is_ok());
    if limit == 0 || !within {
        return Err(violation(
            "limit",
            &format!("limit must be from 1 to {max_top}"),
        ));
    }
    let after = match query.cursor.as_deref() {
        None => None,
        Some(raw) => Some(
            PageCursor::decode(raw).ok_or_else(|| violation("cursor", "cursor is not valid"))?,
        ),
    };
    Ok(Page { after, limit })
}

fn record(
    state: &AppState,
    ctx: &SecurityContext,
    headers: &HeaderMap,
    action: Action,
    token_id: Uuid,
    details: serde_json::Value,
) {
    tracing::info!(
        target: "audit",
        event = action.as_str(),
        %token_id,
        person_id = %ctx.subject_id(),
        "personal API token changed"
    );
    state.audit.emit_for(ctx, |tenant| {
        token_audit(tenant, action, ctx, token_id, details, headers)
    });
}

fn token_audit(
    tenant: TenantId,
    action: Action,
    ctx: &SecurityContext,
    token_id: Uuid,
    details: serde_json::Value,
    headers: &HeaderMap,
) -> Event {
    Event::new(
        tenant,
        action,
        Outcome::Success,
        Actor::from_context(ctx),
        Target::new("api_token", token_id.to_string()),
    )
    .impersonator(insight_audit::Impersonator::from_context(ctx))
    .request_id(&correlation_id(headers))
    .details(details)
}

async fn authorize<'a>(
    state: &'a AppState,
    ctx: &SecurityContext,
) -> Result<&'a DatabaseConnection, CanonicalError> {
    if !is_admin(state, ctx).await {
        return Err(ApiTokenError::permission_denied()
            .with_reason("admin_role_required")
            .create());
    }

    Ok(&state.api_tokens_db)
}

async fn is_admin(state: &AppState, ctx: &SecurityContext) -> bool {
    match has_admin_role(state.resolver.as_ref(), owner(ctx)).await {
        Ok(admin) => admin,
        Err(error) => {
            tracing::warn!(error = %error, "admin role check for an API token request failed. The request is refused.");
            false
        }
    }
}

pub(crate) async fn has_admin_role(
    resolver: &dyn crate::identity::PersonResolver,
    owner: Owner,
) -> anyhow::Result<bool> {
    let roles = resolver
        .active_roles(&owner.person_id.to_string(), &owner.tenant_id.to_string())
        .await?;
    Ok(crate::identity::holds_admin_role(&roles))
}

fn entry(row: api_tokens::Model) -> ApiTokenEntry {
    ApiTokenEntry {
        token_id: row.id.to_string(),
        label: row.label,
        hint: row.hint,
        scopes: scope_names(&TokenScopes::from_column(&row.scopes)),
        created_at: timestamp(row.created_at),
        expires_at: timestamp(row.expires_at),
    }
}

fn scope_names(scopes: &TokenScopes) -> Vec<String> {
    scopes.names().map(str::to_owned).collect()
}

fn timestamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn violation(field: &str, description: &str) -> CanonicalError {
    ApiTokenError::invalid_argument()
        .with_field_violation(field, description, "INVALID")
        .create()
}

fn not_found(token_id: Uuid) -> CanonicalError {
    ApiTokenError::not_found("token not found")
        .with_resource(token_id.to_string())
        .create()
}

fn mint_failed(error: CryptoError) -> CanonicalError {
    tracing::error!(
        error = %error,
        "API token mint read from the crypto RNG failed. The request returns 500."
    );
    CanonicalError::internal("failed to create the token").create()
}

fn store_failed(operation: &str, error: &DbErr) -> CanonicalError {
    tracing::error!(
        error = %error,
        operation,
        "personal API token query in MariaDB failed. The request returns 500."
    );
    CanonicalError::internal("personal API token store failed").create()
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, HeaderValue};
    use serde_json::json;
    use toolkit_security::SecurityContext;
    use uuid::Uuid;

    use insight_audit::{Action, Outcome, SubjectType, TenantId};

    use super::{CreatedApiToken, token_audit};

    #[test]
    fn a_token_audit_event_names_the_token_the_owner_and_the_tenant()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut headers = HeaderMap::new();
        headers.insert("x-correlation-id", HeaderValue::from_static("corr-7"));
        let details = json!({ "reason": "superseded" });

        let mut tenants_seen = Vec::new();
        for _ in 0..2 {
            let (tenant, owner, token_id) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
            let ctx = SecurityContext::builder()
                .subject_id(owner)
                .subject_type("user")
                .subject_tenant_id(tenant)
                .build()?;

            let event = token_audit(
                TenantId::try_from(&ctx)?,
                Action::ApiTokenRevoked,
                &ctx,
                token_id,
                details.clone(),
                &headers,
            )
            .into_envelope("authenticator", Uuid::now_v7(), chrono::Utc::now());

            assert_eq!(event.action, Action::ApiTokenRevoked);
            assert_eq!(event.outcome, Outcome::Success);
            assert_eq!(
                event.tenant_id.as_uuid(),
                tenant,
                "the event keeps its own tenant"
            );
            assert_eq!(event.actor.subject_type, SubjectType::Person);
            assert_eq!(event.actor.id, owner.to_string());
            assert_eq!(event.request_id, "corr-7");
            assert_eq!(event.target.target_type, "api_token");
            assert_eq!(event.target.id, token_id.to_string());
            assert_eq!(event.details, details);
            tenants_seen.push(event.tenant_id);
        }
        assert_ne!(
            tenants_seen[0], tenants_seen[1],
            "two callers of two tenants never share an event tenant"
        );
        Ok(())
    }

    #[test]
    fn a_created_token_never_prints_its_secret() {
        let created = CreatedApiToken {
            token_id: "t-1".to_owned(),
            token: "iapi_synthetic-token-never-printed".to_owned(),
            label: "laptop".to_owned(),
            hint: "iapi_v1_0123ab******nted".to_owned(),
            scopes: vec!["v3:api".to_owned()],
            created_at: "2026-11-12T10:00:00Z".to_owned(),
            expires_at: "2027-11-12T10:00:00Z".to_owned(),
        };

        let printed = format!("{created:?}");

        assert!(!printed.contains("never-printed"), "leaked: {printed}");
        assert!(printed.contains("laptop"), "lost the label: {printed}");
    }
}
