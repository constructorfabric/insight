use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Extension, Path},
    http::{HeaderMap, StatusCode},
};
use insight_audit::Action;
use serde_json::json;
use toolkit::api::{OpenApiRegistry, OperationBuilder, ParamSpec};
use toolkit_canonical_errors::{CanonicalError, Http};
use toolkit_security::SecurityContext;
use uuid::Uuid;

use super::connector_instances::{StatusUnread, Store, instance_status};
use super::{ADMIN_ONLY, AppState, error::ConnectorSyncError, require_admin};
use crate::domain::connector_catalog::ConnectorCatalog;
use crate::domain::{
    connector_schedules::{self, Instance, Tenant, validation::Violation},
    sync_actions::{self, CancelRequest, Error, Receipt},
};

const START: &str = "/v1/connectors/{connector}/{source_id}/syncs";
const CANCEL: &str = "/v1/connectors/{connector}/{source_id}/syncs/{run_id}/cancel";
const IDEMPOTENCY_KEY: &str = "Idempotency-Key";

pub(super) fn register(router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    let router = OperationBuilder::post(START)
        .operation_id("connectors_api.sync.start")
        .summary("Start one connector sync outside its schedule (admin)")
        .authenticated()
        .no_license_required()
        .path_param("connector", "Connector name")
        .path_param("source_id", "Connector instance source id")
        .param(
            ParamSpec::header(IDEMPOTENCY_KEY)
                .required(true)
                .description("UUID for this confirmed start request"),
        )
        .json_response_with_schema::<Receipt>(
            openapi,
            StatusCode::ACCEPTED,
            "The sync run is accepted",
        )
        .standard_errors(openapi)
        .problem_response(
            openapi,
            StatusCode::CONFLICT,
            "The actions of the instance do not hold sync_now, or a sync of the instance runs",
        )
        .error_503(openapi)
        .handler(start)
        .register(router, openapi);
    OperationBuilder::post(CANCEL)
        .operation_id("connectors_api.sync.cancel")
        .summary("Request cancellation of one connector sync run (admin)")
        .authenticated()
        .no_license_required()
        .path_param("connector", "Connector name")
        .path_param("source_id", "Connector instance source id")
        .path_param("run_id", "Sync run UUID from connector health")
        .json_request::<CancelRequest>(openapi, "Execution start from the displayed sync run")
        .json_response_with_schema::<Receipt>(
            openapi,
            StatusCode::ACCEPTED,
            "The cancellation is accepted or the run already ended",
        )
        .standard_errors(openapi)
        .error_409(openapi)
        .error_503(openapi)
        .handler(cancel)
        .register(router, openapi)
}

async fn start(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(catalog): Extension<Arc<ConnectorCatalog>>,
    Extension(store): Extension<Store>,
    headers: HeaderMap,
    Path((connector, source)): Path<(String, String)>,
) -> Result<(StatusCode, Json<Receipt>), CanonicalError> {
    require_admin(&state, &headers, admin_only).await?;
    let instance = Instance::parse(&connector, &source).map_err(invalid_path)?;
    let id = headers
        .get(IDEMPOTENCY_KEY)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| invalid(IDEMPOTENCY_KEY))?;
    let tenant = require_hosted_tenant(&state, &ctx, &instance)?;
    let decision = instance_status(&state, &catalog, store.as_deref(), &ctx, &instance)
        .await
        .map_err(|StatusUnread| domain_error(&instance, Error::Unavailable))?;
    let receipt = sync_actions::start(&state, tenant, &instance, id, decision.as_ref())
        .await
        .map_err(|error| domain_error(&instance, error))?;
    super::audit_instance(
        &state,
        &ctx,
        &headers,
        Action::SyncStarted,
        (instance.connector(), instance.source_id()),
        json!({"sync_id": receipt.sync_id}),
    );
    Ok((StatusCode::ACCEPTED, Json(receipt)))
}

async fn cancel(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    headers: HeaderMap,
    Path((connector, source, run)): Path<(String, String, String)>,
    Json(request): Json<CancelRequest>,
) -> Result<(StatusCode, Json<Receipt>), CanonicalError> {
    require_admin(&state, &headers, admin_only).await?;
    let instance = Instance::parse(&connector, &source).map_err(invalid_path)?;
    let id = Uuid::parse_str(&run).map_err(|_| invalid("run_id"))?;
    let tenant = require_hosted_tenant(&state, &ctx, &instance)?;
    let receipt = sync_actions::cancel(&state, tenant, &instance, id, request)
        .await
        .map_err(|error| domain_error(&instance, error))?;
    super::audit_instance(
        &state,
        &ctx,
        &headers,
        Action::SyncCancelled,
        (instance.connector(), instance.source_id()),
        json!({"sync_id": receipt.sync_id}),
    );
    Ok((StatusCode::ACCEPTED, Json(receipt)))
}

fn require_hosted_tenant(
    state: &AppState,
    ctx: &SecurityContext,
    instance: &Instance,
) -> Result<Tenant, CanonicalError> {
    if state.cluster.client.is_none() {
        return Err(domain_error(instance, Error::Unavailable));
    }
    Tenant::parse(ctx.subject_tenant_id()).ok_or_else(|| {
        ConnectorSyncError::permission_denied()
            .with_reason("the caller has no tenant")
            .create()
    })
}

fn admin_only() -> CanonicalError {
    ConnectorSyncError::permission_denied()
        .with_reason(ADMIN_ONLY)
        .create()
}

fn invalid(field: &str) -> CanonicalError {
    ConnectorSyncError::invalid_argument()
        .with_field_violation(field, "A valid UUID is required", "INVALID")
        .create()
}

fn invalid_path(problem: Violation) -> CanonicalError {
    ConnectorSyncError::invalid_argument()
        .with_field_violation(&problem.field, problem.problem, "INVALID")
        .create()
}

fn domain_error(instance: &Instance, error: Error) -> CanonicalError {
    match error {
        Error::NotFound | Error::Schedule(connector_schedules::Error::NotFound { .. }) => {
            ConnectorSyncError::not_found("The connector or sync run was not found.")
                .with_resource("connector sync")
                .create()
        }
        Error::Paused | Error::NotReady | Error::Active | Error::Stale => {
            ConnectorSyncError::failed_precondition()
                .with_precondition_violation("sync", error.to_string(), "SYNC_UNAVAILABLE")
                .with_override(Http::status_code(409))
                .create()
        }
        Error::Kubernetes(kube::Error::Api(ref response)) if response.code == 409 => {
            ConnectorSyncError::failed_precondition()
                .with_precondition_violation(
                    "sync",
                    "The sync changed. Reload the page and try again.",
                    "SYNC_CHANGED",
                )
                .with_override(Http::status_code(409))
                .create()
        }
        other => {
            if let Some(refusal) = super::error::quota_refusal("connector sync", &other) {
                return refusal;
            }
            tracing::warn!(
                error = %other,
                connector = instance.connector(),
                source_id = instance.source_id(),
                "The connector sync operation did not complete."
            );
            CanonicalError::service_unavailable()
                .with_detail("Syncs cannot be started or stopped now. Try again later.")
                .create()
        }
    }
}
