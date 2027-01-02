use std::sync::Arc;

use axum::extract::{Extension, Path};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use insight_audit::{Action, Target};
use serde_json::json;
use toolkit::api::{OpenApiRegistry, OperationBuilder, ParamSpec};
use toolkit_canonical_errors::{CanonicalError, Http, resource_error};

use super::AppState;
use super::audit::{Audit, DASHBOARD};
use super::definitions::listed_json;
use super::errors::ApiErrors;
use crate::v3::domain::definition::{DefinitionId, DefinitionKind};
use crate::v3::domain::pins::{self, PinError};

#[resource_error("gts.cf.insight.insight_v3_core.pins.v1~")]
struct PinApiError;

impl ApiErrors for PinApiError {
    fn invalid_field(field: &str, detail: String) -> CanonicalError {
        Self::invalid_argument()
            .with_field_violation(field, detail, "INVALID")
            .create()
    }

    fn timed_out(detail: &str) -> CanonicalError {
        Self::deadline_exceeded(detail).create()
    }

    fn name_taken(name: &str) -> CanonicalError {
        Self::already_exists(format!("`{name}` is already taken"))
            .with_resource(name)
            .create()
    }

    fn missing(resource: &str, detail: String) -> CanonicalError {
        Self::not_found(detail).with_resource(resource).create()
    }

    fn oversized(field: &str, detail: &str) -> CanonicalError {
        Self::invalid_argument()
            .with_field_violation(field, detail, "TOO_LARGE")
            .create()
    }
}

fn pin_error(error: PinError) -> CanonicalError {
    let detail = error.to_string();

    match error {
        PinError::DashboardNotFound(name) => {
            PinApiError::not_found(detail).with_resource(name).create()
        }
        PinError::TooMany => PinApiError::failed_precondition()
            .with_precondition_violation("name", detail, "too_many")
            .with_override(Http::status_code(StatusCode::CONFLICT.as_u16()))
            .create(),
        PinError::Store(source) => PinApiError::definition_store_error(source),
    }
}

fn unidentified() -> CanonicalError {
    PinApiError::permission_denied()
        .with_reason(crate::v3::api::UNIDENTIFIED)
        .create()
}

fn id_param() -> ParamSpec {
    ParamSpec::path("dashboard_id").description("Dashboard id")
}

fn dashboard_id(raw: &str) -> Result<DefinitionId, CanonicalError> {
    DefinitionId::parse(raw).map_err(|_| PinApiError::malformed_id(DefinitionKind::Dashboard, raw))
}

pub(crate) fn register_routes(
    router: Router,
    openapi: &dyn OpenApiRegistry,
    state: &Arc<AppState>,
) -> Router {
    let list = OperationBuilder::get("/v1/pins")
        .operation_id("insight_v3_core.pins.list")
        .summary("List the dashboards the caller pinned and still sees")
        .authenticated()
        .no_license_required()
        .exposed()
        .json_response(
            StatusCode::OK,
            "The caller's pinned dashboards by id and name, oldest pin first",
        )
        .error_401(openapi)
        .error_403(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(list_pins)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()));

    let pin = OperationBuilder::put("/v1/pins/{dashboard_id}")
        .operation_id("insight_v3_core.pins.pin")
        .summary("Pin a dashboard for the caller; a pinned one keeps its place")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(id_param())
        .no_content_response(StatusCode::NO_CONTENT, "Pinned")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_409(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(pin_dashboard)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()));

    let unpin = OperationBuilder::delete("/v1/pins/{dashboard_id}")
        .operation_id("insight_v3_core.pins.unpin")
        .summary("Unpin a dashboard for the caller, whether or not it was pinned")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(id_param())
        .no_content_response(StatusCode::NO_CONTENT, "Not pinned")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(unpin_dashboard)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()));

    router.merge(list).merge(pin).merge(unpin)
}

async fn list_pins(
    Extension(state): Extension<Arc<AppState>>,
    auth: crate::v3::api::Authenticated,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::caller(&state, &auth, unidentified).await?;

    let pins = state
        .of(caller.tenant)
        .pins()
        .pins_of(caller)
        .await
        .map_err(pin_error)?;

    Ok(Json(json!({ "pins": listed_json(&pins) })).into_response())
}

async fn pin_dashboard(
    Extension(state): Extension<Arc<AppState>>,
    Path(id): Path<String>,
    auth: crate::v3::api::Authenticated,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::caller(&state, &auth, unidentified).await?;

    let dashboard = dashboard_id(&id)?;
    pins::pin(state.of(caller.tenant).store(), caller, &dashboard)
        .await
        .map_err(pin_error)?;
    Audit::of_request(&state, &auth, caller).emit(
        Action::PinCreated,
        Target::new(DASHBOARD, dashboard.as_str()),
        serde_json::json!({}),
    );

    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn unpin_dashboard(
    Extension(state): Extension<Arc<AppState>>,
    Path(id): Path<String>,
    auth: crate::v3::api::Authenticated,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::caller(&state, &auth, unidentified).await?;

    let dashboard = dashboard_id(&id)?;
    pins::unpin(state.of(caller.tenant).store(), caller, &dashboard)
        .await
        .map_err(pin_error)?;
    Audit::of_request(&state, &auth, caller).emit(
        Action::PinDeleted,
        Target::new(DASHBOARD, dashboard.as_str()),
        serde_json::json!({}),
    );

    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests;
