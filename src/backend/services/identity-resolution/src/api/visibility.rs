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
use super::error::VisibilityError;
use super::gate::Operator;
use super::listing::PageLimit;
use crate::infra::db::visibility_repo::{self, Visibility};

const LIST_DEFAULT_LIMIT: u64 = 50;
const LIST_MAX_LIMIT: u64 = 500;
const MAX_REASON_LEN: usize = 500;

/// Body of `POST /v1/visibility` — grant a viewer visibility over a target
/// (or the whole tree when `viewed_person_id` is omitted).
#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateVisibilityRequest {
    pub viewer_person_id: Uuid,
    #[serde(default)]
    pub viewed_person_id: Option<Uuid>,
    /// Optional grant start; defaults to now when omitted. Accepts RFC-3339
    /// (`Z`/offset), zone-less, or date-only, normalised to naive-UTC.
    #[serde(default, deserialize_with = "super::datetime::deserialize_opt")]
    pub valid_from: Option<DateTime>,
    #[serde(default)]
    pub reason: Option<String>,
}
impl toolkit::api::api_dto::RequestApiDto for CreateVisibilityRequest {}

/// One visibility grant.
#[derive(Debug, Serialize, ToSchema)]
pub struct VisibilityResponse {
    pub visibility_id: Uuid,
    pub insight_tenant_id: Uuid,
    pub viewer_person_id: Uuid,
    pub viewed_person_id: Option<Uuid>,
    pub valid_from: String,
    pub valid_to: Option<String>,
    pub author_person_id: Uuid,
    pub reason: Option<String>,
    pub created_at: String,
}
impl toolkit::api::api_dto::ResponseApiDto for VisibilityResponse {}

impl From<Visibility> for VisibilityResponse {
    fn from(v: Visibility) -> Self {
        Self {
            visibility_id: v.visibility_id,
            insight_tenant_id: v.insight_tenant_id,
            viewer_person_id: v.viewer_person_id,
            viewed_person_id: v.viewed_person_id,
            valid_from: super::datetime::fmt_ts(v.valid_from),
            valid_to: v.valid_to.map(super::datetime::fmt_ts),
            author_person_id: v.author_person_id,
            reason: v.reason,
            created_at: super::datetime::fmt_ts(v.created_at),
        }
    }
}

/// List wrapper.
#[derive(Debug, Serialize, ToSchema)]
pub struct VisibilityListResponse {
    pub items: Vec<VisibilityResponse>,
    /// The cursor is declared but pagination is not implemented — always
    /// `null`; the route returns every row.
    pub next_cursor: Option<String>,
}
impl toolkit::api::api_dto::ResponseApiDto for VisibilityListResponse {}

/// Optional `DELETE` body carrying a revoke reason.
#[derive(Debug, Deserialize, ToSchema)]
pub struct RevokeReasonRequest {
    #[serde(default)]
    pub reason: Option<String>,
}
impl toolkit::api::api_dto::RequestApiDto for RevokeReasonRequest {}

#[derive(Debug, Deserialize)]
pub struct ListParams {
    pub viewer: Option<Uuid>,
    pub viewed: Option<Uuid>,
    pub active: Option<bool>,
    pub limit: PageLimit,
}

pub async fn create_visibility(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(author): Extension<Operator>,
    headers: HeaderMap,
    CanonicalJson(req): CanonicalJson<CreateVisibilityRequest>,
) -> Result<impl IntoResponse, CanonicalError> {
    if req.viewer_person_id.is_nil() {
        return Err(VisibilityError::invalid_argument()
            .with_field_violation(
                "viewer_person_id",
                "viewer_person_id is required",
                "INVALID",
            )
            .create());
    }
    if req.viewed_person_id == Some(Uuid::nil()) {
        return Err(VisibilityError::invalid_argument()
            .with_field_violation(
                "viewed_person_id",
                "viewed_person_id must not be the nil UUID; omit it for whole-tree visibility",
                "invalid_viewed_person_id",
            )
            .create());
    }
    if !reason_valid(req.reason.as_deref()) {
        return Err(reason_too_long());
    }

    let visibility_id = Uuid::now_v7();
    visibility_repo::insert(
        &state.db,
        visibility_id,
        &ctx,
        req.viewer_person_id,
        req.viewed_person_id,
        req.valid_from,
        author.person_id(),
        req.reason.as_deref(),
    )
    .await
    .map_err(|e| {
        tracing::error!(error = %e, "insert visibility failed");
        CanonicalError::internal("failed to create grant").create()
    })?;
    tracing::info!(%visibility_id, viewer = %req.viewer_person_id, author_person_id = %author.person_id(), "visibility.create");
    audit::record(
        &state,
        &ctx,
        &headers,
        Action::VisibilityCreated,
        (audit::VISIBILITY, visibility_id),
        serde_json::json!({ "viewer_person_id": req.viewer_person_id, "viewed_person_id": req.viewed_person_id }),
    );

    let created = visibility_repo::get_by_id(&state.db, &ctx, visibility_id)
        .await
        .map_err(read_err)?
        .ok_or_else(|| CanonicalError::internal("grant vanished after insert").create())?;

    let location = format!("/v1/visibility/{visibility_id}");
    Ok((
        StatusCode::CREATED,
        [(LOCATION, location)],
        Json(VisibilityResponse::from(created)),
    ))
}

pub async fn list_visibility(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    _: Extension<Operator>,
    Query(params): Query<ListParams>,
) -> Result<impl IntoResponse, CanonicalError> {
    let limit = params.limit.clamp(LIST_DEFAULT_LIMIT, LIST_MAX_LIMIT);
    let rows = visibility_repo::list(
        &state.db,
        &ctx,
        params.viewer,
        params.viewed,
        params.active.unwrap_or(false),
        limit,
    )
    .await
    .map_err(read_err)?;
    let items = rows.into_iter().map(VisibilityResponse::from).collect();
    Ok(Json(VisibilityListResponse {
        items,
        next_cursor: None,
    }))
}

pub async fn delete_visibility(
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

    let Some(existing) = visibility_repo::get_by_id(&state.db, &ctx, id)
        .await
        .map_err(read_err)?
    else {
        return Err(VisibilityError::not_found("visibility not found")
            .with_resource(id.to_string())
            .create());
    };

    let rows = visibility_repo::soft_delete(&state.db, &ctx, id, reason.as_deref())
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "revoke visibility failed");
            CanonicalError::internal("failed to revoke grant").create()
        })?;
    tracing::info!(visibility_id = %id, rows_affected = rows, author_person_id = %author.person_id(), "visibility.revoke");
    if rows > 0 {
        audit::record(
            &state,
            &ctx,
            &headers,
            Action::VisibilityDeleted,
            (audit::VISIBILITY, id),
            serde_json::json!({ "viewer_person_id": existing.viewer_person_id, "viewed_person_id": existing.viewed_person_id }),
        );
    }
    Ok(StatusCode::NO_CONTENT)
}

// Takes the error by value so it can be used directly as `.map_err(read_err)`.
#[expect(clippy::needless_pass_by_value)]
fn read_err(e: anyhow::Error) -> CanonicalError {
    tracing::error!(error = %e, "visibility query failed");
    CanonicalError::internal("failed to read grants").create()
}

fn reason_valid(reason: Option<&str>) -> bool {
    reason.is_none_or(|r| r.chars().count() <= MAX_REASON_LEN)
}

fn reason_too_long() -> CanonicalError {
    VisibilityError::invalid_argument()
        .with_field_violation(
            "reason",
            "reason must be at most 500 characters",
            "invalid_reason",
        )
        .create()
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
