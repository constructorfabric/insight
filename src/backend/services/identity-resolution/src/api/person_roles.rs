use std::sync::Arc;

use axum::Json;
use axum::extract::{Extension, Path, Query};
use axum::http::header::LOCATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use insight_audit::Action;
use sea_orm::prelude::DateTime;
use serde::{Deserialize, Serialize};
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;
use utoipa::ToSchema;
use uuid::Uuid;

use super::AppState;
use super::audit;
use super::canonical_json::CanonicalJson;
use super::error::PersonRoleError;
use super::gate::{self, Operator};
use super::listing::PageLimit;
use crate::domain::built_in_role::Refusal;
use crate::infra::db::person_roles_repo::{self, Grant, PersonRole, Revoke};

const LIST_DEFAULT_LIMIT: u64 = 50;
const LIST_MAX_LIMIT: u64 = 500;
const MAX_REASON_LEN: usize = 500;

/// Body of `POST /v1/person-roles` — grant a role to a person.
#[derive(Debug, Deserialize, ToSchema)]
pub struct CreatePersonRoleRequest {
    pub person_id: Uuid,
    pub role_id: Uuid,
    /// Optional assignment start; defaults to now when omitted. Accepts RFC-3339
    /// (`Z`/offset), zone-less, or date-only, normalised to naive-UTC.
    #[serde(default, deserialize_with = "super::datetime::deserialize_opt")]
    pub valid_from: Option<DateTime>,
    #[serde(default)]
    pub reason: Option<String>,
}
impl toolkit::api::api_dto::RequestApiDto for CreatePersonRoleRequest {}

/// One role assignment.
#[derive(Debug, Serialize, ToSchema)]
pub struct PersonRoleResponse {
    pub person_role_id: Uuid,
    pub insight_tenant_id: Uuid,
    pub person_id: Uuid,
    pub role_id: Uuid,
    pub valid_from: String,
    pub valid_to: Option<String>,
    pub author_person_id: Uuid,
    pub reason: Option<String>,
    pub created_at: String,
}
impl toolkit::api::api_dto::ResponseApiDto for PersonRoleResponse {}

impl From<PersonRole> for PersonRoleResponse {
    fn from(p: PersonRole) -> Self {
        Self {
            person_role_id: p.person_role_id,
            insight_tenant_id: p.insight_tenant_id,
            person_id: p.person_id,
            role_id: p.role_id,
            valid_from: super::datetime::fmt_ts(p.valid_from),
            valid_to: p.valid_to.map(super::datetime::fmt_ts),
            author_person_id: p.author_person_id,
            reason: p.reason,
            created_at: super::datetime::fmt_ts(p.created_at),
        }
    }
}

/// List wrapper.
#[derive(Debug, Serialize, ToSchema)]
pub struct PersonRoleListResponse {
    pub items: Vec<PersonRoleResponse>,
    /// The cursor is declared but pagination is not implemented — always
    /// `null`; the route returns every row.
    pub next_cursor: Option<String>,
}
impl toolkit::api::api_dto::ResponseApiDto for PersonRoleListResponse {}

/// Optional `DELETE` body carrying a revoke reason.
#[derive(Debug, Deserialize, ToSchema)]
pub struct RevokeReasonRequest {
    #[serde(default)]
    pub reason: Option<String>,
}
impl toolkit::api::api_dto::RequestApiDto for RevokeReasonRequest {}

#[derive(Debug, Deserialize)]
pub struct ListParams {
    pub person: Option<Uuid>,
    pub role: Option<Uuid>,
    pub active: Option<bool>,
    pub limit: PageLimit,
}

pub async fn create_person_role(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(author): Extension<Operator>,
    headers: HeaderMap,
    CanonicalJson(req): CanonicalJson<CreatePersonRoleRequest>,
) -> Result<impl IntoResponse, CanonicalError> {
    if req.person_id.is_nil() {
        return Err(invalid_field(
            "person_id",
            "person_id is required",
            "invalid_person_id",
        ));
    }
    if req.role_id.is_nil() {
        return Err(invalid_field(
            "role_id",
            "role_id is required",
            "invalid_role_id",
        ));
    }
    if !reason_valid(req.reason.as_deref()) {
        return Err(reason_too_long());
    }

    let person_role_id = Uuid::now_v7();
    let grant = person_roles_repo::insert(
        &state.db,
        person_role_id,
        &ctx,
        req.person_id,
        req.role_id,
        req.valid_from,
        author.person_id(),
        req.reason.as_deref(),
    )
    .await
    .map_err(|e| {
        tracing::error!(error = %e, "insert person_role failed");
        CanonicalError::internal("failed to create assignment").create()
    })?;
    match grant {
        Grant::Granted => {}
        Grant::UnknownRole => {
            return Err(invalid_field(
                "role_id",
                "role_id names no role of this tenant",
                "unknown_role",
            ));
        }
        Grant::Refused(refusal) => return Err(refused(&ctx, author, refusal)),
    }
    tracing::info!(%person_role_id, person_id = %req.person_id, role_id = %req.role_id, author_person_id = %author.person_id(), "person_roles.create");
    audit::record(
        &state,
        &ctx,
        &headers,
        Action::PersonRoleCreated,
        (audit::PERSON_ROLE, person_role_id),
        serde_json::json!({ "person_id": req.person_id, "role_id": req.role_id }),
    );

    let created = person_roles_repo::get_by_id(&state.db, &ctx, person_role_id)
        .await
        .map_err(read_err)?
        .ok_or_else(|| CanonicalError::internal("assignment vanished after insert").create())?;

    let location = format!("/v1/person-roles/{person_role_id}");
    Ok((
        StatusCode::CREATED,
        [(LOCATION, location)],
        Json(PersonRoleResponse::from(created)),
    ))
}

pub async fn list_person_roles(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    _: Extension<Operator>,
    Query(params): Query<ListParams>,
) -> Result<impl IntoResponse, CanonicalError> {
    let limit = params.limit.clamp(LIST_DEFAULT_LIMIT, LIST_MAX_LIMIT);
    let rows = person_roles_repo::list(
        &state.db,
        &ctx,
        params.person,
        params.role,
        params.active.unwrap_or(false),
        limit,
    )
    .await
    .map_err(read_err)?;
    let items = rows.into_iter().map(PersonRoleResponse::from).collect();
    Ok(Json(PersonRoleListResponse {
        items,
        next_cursor: None,
    }))
}

pub async fn delete_person_role(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(author): Extension<Operator>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    body: Option<Json<RevokeReasonRequest>>,
) -> Result<impl IntoResponse, CanonicalError> {
    let reason = body.and_then(|Json(b)| b.reason);
    if !reason_valid(reason.as_deref()) {
        return Err(reason_too_long());
    }

    let existing = match person_roles_repo::get_by_id(&state.db, &ctx, id)
        .await
        .map_err(read_err)?
    {
        Some(pr) if pr.valid_to.is_none() => pr,
        _ => return Err(not_found(id)),
    };

    let revoke =
        person_roles_repo::revoke(&state.db, &ctx, id, author.person_id(), reason.as_deref())
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "revoke person_role failed");
                CanonicalError::internal("failed to revoke assignment").create()
            })?;
    match revoke {
        Revoke::Revoked => {}
        Revoke::NotInForce => return Err(not_found(id)),
        Revoke::Refused(refusal) => return Err(refused(&ctx, author, refusal)),
    }

    tracing::info!(person_role_id = %id, person_id = %existing.person_id, role_id = %existing.role_id, author_person_id = %author.person_id(), "person_roles.revoke");
    audit::record(
        &state,
        &ctx,
        &headers,
        Action::PersonRoleDeleted,
        (audit::PERSON_ROLE, id),
        serde_json::json!({ "person_id": existing.person_id, "role_id": existing.role_id }),
    );
    Ok(StatusCode::NO_CONTENT)
}

fn refused(ctx: &SecurityContext, caller: Operator, refusal: Refusal) -> CanonicalError {
    match refusal {
        Refusal::OwnerRequired => {
            gate::log_owner_required(ctx, caller.person_id());
            PersonRoleError::permission_denied()
                .with_reason("owner_role_required")
                .create()
        }
        Refusal::OwnerNeedsAdmin => aborted(
            "only an admin can become an owner; grant the admin role first",
            "owner_needs_admin",
        ),
        Refusal::AlreadyOwner => aborted("this person is already an owner", "already_owner"),
        Refusal::OwnerStartsLater => invalid_field(
            "valid_from",
            "the owner role starts at once; omit valid_from",
            "owner_starts_later",
        ),
        Refusal::OwnerKeepsAdmin => aborted(
            "this person is an owner; revoke the owner role first",
            "owner_keeps_admin",
        ),
        Refusal::LastAdmin => aborted(
            "cannot revoke the last active admin assignment in this tenant",
            "last_admin_protected",
        ),
        Refusal::LastOwner => aborted(
            "cannot revoke the last active owner assignment in this tenant",
            "last_owner_protected",
        ),
    }
}

fn aborted(message: &str, reason: &str) -> CanonicalError {
    PersonRoleError::aborted(message)
        .with_reason(reason)
        .create()
}

fn not_found(id: Uuid) -> CanonicalError {
    PersonRoleError::not_found("person_role not found")
        .with_resource(id.to_string())
        .create()
}

// Takes the error by value so it can be used directly as `.map_err(read_err)`.
#[expect(clippy::needless_pass_by_value)]
fn read_err(e: anyhow::Error) -> CanonicalError {
    tracing::error!(error = %e, "person_roles query failed");
    CanonicalError::internal("failed to read assignments").create()
}

fn reason_valid(reason: Option<&str>) -> bool {
    reason.is_none_or(|r| r.chars().count() <= MAX_REASON_LEN)
}

fn invalid_field(field: &str, message: &str, code: &str) -> CanonicalError {
    PersonRoleError::invalid_argument()
        .with_field_violation(field, message, code)
        .create()
}

fn reason_too_long() -> CanonicalError {
    invalid_field(
        "reason",
        "reason must be at most 500 characters",
        "invalid_reason",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_length_validation() {
        assert!(reason_valid(None), "absent ok");
        assert!(reason_valid(Some("short")), "short ok");
        assert!(reason_valid(Some(&"x".repeat(MAX_REASON_LEN))), "500 ok");
        assert!(
            !reason_valid(Some(&"x".repeat(MAX_REASON_LEN + 1))),
            "501 too long"
        );
    }

    #[test]
    fn limit_clamping() {
        assert_eq!(
            PageLimit(None).clamp(LIST_DEFAULT_LIMIT, LIST_MAX_LIMIT),
            LIST_DEFAULT_LIMIT
        );
        assert_eq!(
            PageLimit(Some(10)).clamp(LIST_DEFAULT_LIMIT, LIST_MAX_LIMIT),
            10
        );
        assert_eq!(
            PageLimit(Some(0)).clamp(LIST_DEFAULT_LIMIT, LIST_MAX_LIMIT),
            1,
            "zero → 1"
        );
        assert_eq!(
            PageLimit(Some(-5)).clamp(LIST_DEFAULT_LIMIT, LIST_MAX_LIMIT),
            1,
            "negative → 1"
        );
        assert_eq!(
            PageLimit(Some(9999)).clamp(LIST_DEFAULT_LIMIT, LIST_MAX_LIMIT),
            LIST_MAX_LIMIT,
            "over cap → 500"
        );
    }
}
