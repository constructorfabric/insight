use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Extension, Path};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use insight_audit::{Action, Target};
use serde::{Deserialize, Serialize};
use toolkit::api::{OpenApiRegistry, OperationBuilder, ParamSpec};
use toolkit_canonical_errors::CanonicalError;
use utoipa::ToSchema;

use super::AppState;
use super::audit::{Audit, DASHBOARD};
use super::definitions::{DefinitionApiError, custom_error};
use super::errors::ApiErrors;
use crate::v3::domain::definition::{DefinitionId, DefinitionKind, DefinitionLabel};

#[derive(Debug, Deserialize, ToSchema)]
struct DuplicateRequest {
    /// What the copy is called: trimmed, 1 to 128 characters.
    name: String,
}

impl toolkit::api::api_dto::RequestApiDto for DuplicateRequest {}

#[derive(Debug, Serialize)]
struct DuplicateResponse {
    id: String,
}

fn denied() -> CanonicalError {
    DefinitionApiError::permission_denied()
        .with_reason(crate::v3::api::ADMIN_ONLY)
        .create()
}

pub(crate) fn register_routes(
    router: Router,
    openapi: &dyn OpenApiRegistry,
    state: &Arc<AppState>,
) -> Router {
    let duplicate = OperationBuilder::post("/v1/dashboards/{id}/duplicate")
        .operation_id("insight_v3_core.dashboards.duplicate")
        .summary("Copy a dashboard under a fresh id as the caller's own, with the caller's folder for it and its tags")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(ParamSpec::path("id").description("The id of the dashboard to copy"))
        .json_request::<DuplicateRequest>(openapi, "The copy's name")
        .json_response(StatusCode::CREATED, "The copy's id")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_409(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(duplicate_dashboard)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()));

    router.merge(duplicate)
}

async fn duplicate_dashboard(
    Extension(state): Extension<Arc<AppState>>,
    Path(id): Path<String>,
    auth: crate::v3::api::Authenticated,
    body: Result<Json<DuplicateRequest>, JsonRejection>,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::require_admin(&state, &auth, denied).await?;
    let Json(request) = body.map_err(|error| DefinitionApiError::unreadable_body(&error))?;

    let from = DefinitionId::parse(&id)
        .map_err(|_| DefinitionApiError::malformed_id(DefinitionKind::Dashboard, &id))?;
    let name =
        DefinitionLabel::parse(&request.name).map_err(DefinitionApiError::definition_error)?;
    let to = state
        .of(caller.tenant)
        .surfaces(caller)
        .duplicate(&from, &name)
        .await
        .map_err(custom_error)?;
    Audit::of_request(&state, &auth, caller).emit(
        Action::DefinitionCreated,
        Target::new(DASHBOARD, to.as_str()),
        serde_json::json!({ "name": name.as_str(), "duplicated_from": from.as_str() }),
    );

    let created = DuplicateResponse {
        id: to.into_string(),
    };
    Ok((StatusCode::CREATED, Json(created)).into_response())
}

#[cfg(test)]
mod tests;
