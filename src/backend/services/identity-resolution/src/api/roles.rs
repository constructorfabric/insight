use std::sync::Arc;

use axum::Json;
use axum::extract::{Extension, Path};
use axum::http::header::LOCATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use insight_audit::Action;
use serde::{Deserialize, Serialize};
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;
use utoipa::ToSchema;
use uuid::Uuid;

use super::AppState;
use super::audit;
use super::canonical_json::CanonicalJson;
use super::error::RoleError;
use super::gate::Operator;
use crate::infra::db::roles_repo::{self, InsertRoleError, Role, RoleScope};

const MAX_ROLE_NAME_LEN: usize = 64;

/// Body of `POST /v1/roles`.
#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateRoleRequest {
    pub name: String,
}
impl toolkit::api::api_dto::RequestApiDto for CreateRoleRequest {}

/// One role in the catalogue.
#[derive(Debug, Serialize, ToSchema)]
pub struct RoleResponse {
    pub role_id: Uuid,
    pub name: String,
}
impl toolkit::api::api_dto::ResponseApiDto for RoleResponse {}

impl From<Role> for RoleResponse {
    fn from(r: Role) -> Self {
        Self {
            role_id: r.role_id,
            name: r.name,
        }
    }
}

/// List wrapper.
#[derive(Debug, Serialize, ToSchema)]
pub struct RoleListResponse {
    pub items: Vec<RoleResponse>,
    /// The cursor is declared but pagination is not implemented — always
    /// `null`; the route returns every row.
    pub next_cursor: Option<String>,
}
impl toolkit::api::api_dto::ResponseApiDto for RoleListResponse {}

pub async fn create_role(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(author): Extension<Operator>,
    headers: HeaderMap,
    CanonicalJson(req): CanonicalJson<CreateRoleRequest>,
) -> Result<impl IntoResponse, CanonicalError> {
    let name = req.name.trim().to_owned();
    if !role_name_valid(&name) {
        return Err(RoleError::invalid_argument()
            .with_field_violation(
                "name",
                "name must be non-empty and at most 64 characters",
                "INVALID",
            )
            .create());
    }

    if roles_repo::get_by_name(&state.db, &ctx, &name)
        .await
        .map_err(read_err)?
        .is_some()
    {
        return Err(already_exists(&name));
    }

    let role_id = Uuid::now_v7();
    match roles_repo::insert_role(&state.db, &ctx, role_id, &name).await {
        Ok(()) => {}
        Err(InsertRoleError::NameTaken) => return Err(already_exists(&name)),
        Err(InsertRoleError::Reread(e)) => return Err(read_err(e)),
        Err(InsertRoleError::Insert(e)) => {
            tracing::error!(error = %e, "insert role failed");
            return Err(CanonicalError::internal("failed to create role").create());
        }
    }
    tracing::info!(%role_id, %name, author_person_id = %author.person_id(), "roles.create");
    audit::record(
        &state,
        &ctx,
        &headers,
        Action::RoleCreated,
        (audit::ROLE, role_id),
        serde_json::json!({ "name": name }),
    );

    let location = format!("/v1/roles/{role_id}");
    let body = RoleResponse { role_id, name };
    Ok((StatusCode::CREATED, [(LOCATION, location)], Json(body)))
}

pub async fn list_roles(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    _: Extension<Operator>,
) -> Result<impl IntoResponse, CanonicalError> {
    let roles = roles_repo::list_visible(&state.db, &ctx)
        .await
        .map_err(read_err)?;
    let items = roles.into_iter().map(RoleResponse::from).collect();
    Ok(Json(RoleListResponse {
        items,
        next_cursor: None,
    }))
}

pub async fn delete_role(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(author): Extension<Operator>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<impl IntoResponse, CanonicalError> {
    let existing = roles_repo::get_by_id(&state.db, &ctx, id)
        .await
        .map_err(read_err)?
        .ok_or_else(|| not_found(id))?;
    match existing.scope {
        RoleScope::BuiltIn => return Err(built_in(id)),
        RoleScope::Tenant => {}
    }

    let deleted = roles_repo::try_delete_if_unused(&state.db, &ctx, id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "delete role failed");
            CanonicalError::internal("failed to delete role").create()
        })?;
    if deleted == 1 {
        tracing::info!(role_id = %id, name = %existing.name, author_person_id = %author.person_id(), "roles.delete");
        audit::record(
            &state,
            &ctx,
            &headers,
            Action::RoleDeleted,
            (audit::ROLE, id),
            serde_json::json!({ "name": existing.name }),
        );
        return Ok(StatusCode::NO_CONTENT);
    }

    if roles_repo::get_by_id(&state.db, &ctx, id)
        .await
        .map_err(read_err)?
        .is_none()
    {
        return Err(not_found(id));
    }
    let live = roles_repo::count_active_assignments(&state.db, &ctx, id)
        .await
        .map_err(read_err)?;
    Err(RoleError::aborted(format!(
        "role has {live} active assignment(s); revoke them before deletion"
    ))
    .with_reason("role_in_use")
    .create())
}

fn not_found(id: Uuid) -> CanonicalError {
    RoleError::not_found("role not found")
        .with_resource(id.to_string())
        .create()
}

fn built_in(id: Uuid) -> CanonicalError {
    RoleError::aborted("a built-in role is read-only")
        .with_reason("role_built_in")
        .with_resource(id.to_string())
        .create()
}

fn already_exists(name: &str) -> CanonicalError {
    RoleError::already_exists(format!("role name '{name}' already exists"))
        .with_resource(name.to_owned())
        .create()
}

// Takes the error by value so it can be used directly as `.map_err(read_err)`.
#[expect(clippy::needless_pass_by_value)]
fn read_err(e: anyhow::Error) -> CanonicalError {
    tracing::error!(error = %e, "roles query failed");
    CanonicalError::internal("failed to read roles").create()
}

fn role_name_valid(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= MAX_ROLE_NAME_LEN
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_name_validation() {
        assert!(role_name_valid("admin"));
        assert!(
            role_name_valid(&"a".repeat(MAX_ROLE_NAME_LEN)),
            "64 chars ok"
        );
        assert!(!role_name_valid(""), "empty");
        assert!(!role_name_valid("   "), "whitespace-only");
        assert!(
            !role_name_valid(&"a".repeat(MAX_ROLE_NAME_LEN + 1)),
            "65 chars too long"
        );
    }
}
