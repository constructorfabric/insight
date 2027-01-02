use std::sync::Arc;

use axum::extract::{Extension, Path};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use toolkit::api::{OpenApiRegistry, OperationBuilder, ParamSpec};
use toolkit_canonical_errors::{CanonicalError, resource_error};

use super::AppState;
use super::errors::ApiErrors;
use crate::v3::domain::definition::{DefinitionId, DefinitionKind};
use crate::v3::domain::query::time_window::WindowRequest;

#[resource_error("gts.cf.insight.insight_v3_core.metric_run.v1~")]
struct MetricRunApiError;

impl ApiErrors for MetricRunApiError {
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

pub(crate) fn register_routes(
    router: Router,
    openapi: &dyn OpenApiRegistry,
    state: Arc<AppState>,
) -> Router {
    let id_param = ParamSpec::path("id").description("Metric id");

    let run = OperationBuilder::post("/v1/metrics/{id}/run")
        .operation_id("insight_v3_core.metrics.run")
        .summary("Compile and run a metric")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(id_param)
        .json_response(StatusCode::OK, "Query result")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_429(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(run_metric)
        .register(Router::new(), openapi)
        .layer(Extension(state));

    router.merge(run)
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RunBody {
    #[serde(default)]
    range: Option<String>,
    #[serde(default)]
    bucket: Option<bool>,
    #[serde(default)]
    previous: bool,
}

async fn run_metric(
    Extension(state): Extension<Arc<AppState>>,
    Path(id): Path<String>,
    auth: crate::v3::api::Authenticated,
    body: Option<Json<serde_json::Value>>,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::require_admin(&state, &auth, || {
        MetricRunApiError::permission_denied()
            .with_reason(crate::v3::api::ADMIN_ONLY)
            .create()
    })
    .await?;

    let id = DefinitionId::parse(&id)
        .map_err(|_| MetricRunApiError::malformed_id(DefinitionKind::Metric, &id))?;
    let requested = window(body)?;

    let result = state
        .of(caller.tenant)
        .metric_runs()
        .run(&id, &requested)
        .await
        .map_err(MetricRunApiError::custom_error)?;

    Ok(Json(result).into_response())
}

pub(super) fn window(
    body: Option<Json<serde_json::Value>>,
) -> Result<WindowRequest, CanonicalError> {
    let asked = match body {
        Some(Json(value)) => {
            serde_json::from_value::<RunBody>(value).map_err(|error| run_body_error(&error))?
        }
        None => RunBody::default(),
    };

    let requested = WindowRequest::parse(asked.range.as_deref(), asked.bucket)
        .map_err(|error| MetricRunApiError::window_error(&error))?;
    if !asked.previous {
        return Ok(requested);
    }

    requested
        .previous()
        .map_err(|error| MetricRunApiError::window_error(&error))
}

pub(super) fn run_error(error: crate::v3::domain::surfaces::CustomError) -> CanonicalError {
    MetricRunApiError::custom_error(error)
}

fn run_body_error(error: &serde_json::Error) -> CanonicalError {
    MetricRunApiError::invalid_argument()
        .with_field_violation("body", error.to_string(), "INVALID")
        .create()
}

#[cfg(test)]
mod tests;
