mod connector_catalog;
mod connector_health;
mod connector_instances;
mod connector_schedules;
mod error;
mod ingestion;
mod sync_actions;

pub(crate) use connector_instances::Store;
pub(crate) use ingestion::MAX_CONCURRENT_READS;

use std::sync::Arc;

use authenticator_sdk::Bearer;
use axum::http::{HeaderMap, StatusCode};
use axum::{Extension, Router};
use sea_orm::DatabaseConnection;
use toolkit::api::{OpenApiInfo, OpenApiRegistry, OpenApiRegistryImpl, OperationBuilder};
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;

use crate::domain::connector_catalog::ConnectorCatalog;
use crate::domain::connector_health as connector_health_domain;
use crate::domain::connector_instances::dto::source_id_schema;
use crate::infra::identity::IdentityClient;

pub(crate) const ADMIN_ONLY: &str = "admin role required for this operation";
pub(crate) const AUDIT_SERVICE: &str = "connectors";
const AUDIT_TARGET: &str = "connector_instance";

pub(crate) struct AppState {
    pub(crate) db: DatabaseConnection,
    pub(crate) ch: insight_clickhouse::Client,
    pub(crate) identity: IdentityClient,
    pub(crate) cluster: crate::infra::cluster::Cluster,
    pub(crate) schedule_slots: tokio::sync::Semaphore,
    pub(crate) status_slots: tokio::sync::Semaphore,
    pub(crate) schedule_db_timeout: std::time::Duration,
    pub(crate) ingestion_read_slots: tokio::sync::Semaphore,
    pub(crate) audit: insight_audit::Emitter,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("AppState").finish_non_exhaustive()
    }
}

fn audit_instance(
    state: &AppState,
    ctx: &SecurityContext,
    headers: &HeaderMap,
    action: insight_audit::Action,
    instance: (&str, &str),
    details: serde_json::Value,
) {
    let (connector, source_id) = instance;
    let target = format!("{connector}/{source_id}");
    let fields: Vec<&str> = details["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .collect();
    tracing::info!(
        target: "audit",
        event = action.as_str(),
        tenant_id = %ctx.subject_tenant_id(),
        person_id = %ctx.subject_id(),
        target_type = AUDIT_TARGET,
        target_id = %target,
        fields = ?fields,
        "The service recorded an audit event for a connector instance."
    );
    state.audit.emit_request(
        ctx,
        insight_log_context::correlation_id(headers),
        action,
        insight_audit::Target::new(AUDIT_TARGET, target),
        details,
    );
}

pub(crate) async fn require_admin(
    state: &AppState,
    headers: &HeaderMap,
    denied: fn() -> CanonicalError,
) -> Result<(), CanonicalError> {
    if !state.identity.is_configured() {
        tracing::error!("identity service is not configured; admin access cannot be verified");
        return Err(error::identity_unavailable());
    }
    let bearer = Bearer::forwarded(headers)?;
    let admin = state.identity.is_admin(&bearer).await.map_err(|error| {
        tracing::error!(error = %error, "admin role check failed");
        error::identity_unavailable()
    })?;
    if admin {
        return Ok(());
    }
    Err(denied())
}

pub(crate) fn register_routes(
    host_router: Router,
    openapi: &dyn OpenApiRegistry,
    state: Arc<AppState>,
    catalog: Arc<ConnectorCatalog>,
    store: Store,
) -> Router {
    let api = build_operations(Router::new(), openapi)
        .layer(Extension(state))
        .layer(Extension(catalog))
        .layer(Extension(store))
        .layer(axum::middleware::map_response(
            insight_http_retry_after::retry_after_header,
        ))
        .layer(insight_http_metrics::ServerMetricsLayer::new("connectors"))
        .layer(insight_log_context::LogContextLayer::new());
    host_router.merge(api)
}

fn build_operations(router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    let mut router = router;

    router = OperationBuilder::get("/v1/connector-health")
        .operation_id("analytics_api.connector_health.summary")
        .summary("Recorded sync state of every connector of the caller's tenant")
        .authenticated()
        .no_license_required()
        .json_response_with_schema::<connector_health_domain::ConnectorHealthResponse>(
            openapi,
            StatusCode::OK,
            "One row per connector, ordered by what needs acting on",
        )
        .standard_errors(openapi)
        .handler(connector_health::get_connector_health)
        .register(router, openapi);

    router = OperationBuilder::get("/v1/connector-health/{connector}/syncs")
        .operation_id("analytics_api.connector_health.syncs")
        .summary("Recent syncs of one connector, newest first")
        .authenticated()
        .no_license_required()
        .path_param("connector", "Connector name, as the descriptors spell it")
        .query_param_typed(
            "source_id",
            false,
            "Source id of one installation in the caller's tenant, as its Secret \
             annotates it. Omit it to span every installation in the tenant",
            "string",
        )
        .json_response_with_schema::<connector_health_domain::SyncHistoryResponse>(
            openapi,
            StatusCode::OK,
            "A bounded window of recorded syncs",
        )
        .standard_errors(openapi)
        .handler(connector_health::get_connector_syncs)
        .register(router, openapi);

    // Admin-gated inside the handler and read for the caller's tenant.
    router = OperationBuilder::get("/v1/ingestion/intensity")
        .operation_id("analytics_api.ingestion.intensity")
        .summary("Bronze extraction intensity per bucket")
        .authenticated()
        .no_license_required()
        .query_param_typed("grain", false, "Bucket width: 15m or 1s", "string")
        .query_param_typed(
            "scope",
            false,
            "Bronze database to scope to, e.g. bronze_bamboohr",
            "string",
        )
        .query_param_typed(
            "series",
            false,
            "What one band counts: connector, stream or total",
            "string",
        )
        .query_param_typed("from", false, "Inclusive lower bound, RFC 3339", "string")
        .query_param_typed("to", false, "Exclusive upper bound, RFC 3339", "string")
        .json_response_with_schema::<ingestion::IngestionIntensityResponse>(
            openapi,
            StatusCode::OK,
            "Extraction intensity buckets",
        )
        .standard_errors(openapi)
        .handler(ingestion::get_ingestion_intensity)
        .register(router, openapi);

    router = connector_catalog::register(router, openapi);
    router = connector_instances::register(router, openapi);
    sync_actions::register(connector_schedules::register(router, openapi), openapi)
}

pub(crate) fn openapi_document() -> anyhow::Result<utoipa::openapi::OpenApi> {
    let registry = OpenApiRegistryImpl::new();
    let _ = build_operations(Router::new(), &registry);
    let mut document = registry
        .build_openapi(&OpenApiInfo {
            title: "Connectors API".to_owned(),
            version: "1.0.0".to_owned(),
            description: Some(
                "Connector management service. Mounted at /api/connectors.".to_owned(),
            ),
            servers: Vec::new(),
        })
        .map_err(|error| anyhow::anyhow!("failed to build connectors OpenAPI document: {error}"))?;
    constrain_source_ids(&mut document);
    Ok(document)
}

// WORKAROUND: a toolkit `ParamSpec` has no `pattern` and no `maxLength`.
fn constrain_source_ids(document: &mut utoipa::openapi::OpenApi) {
    let operations = document.paths.paths.values_mut().flat_map(|item| {
        [
            &mut item.get,
            &mut item.put,
            &mut item.post,
            &mut item.delete,
            &mut item.patch,
        ]
        .into_iter()
        .flatten()
    });
    let parameters = operations.flat_map(|operation| operation.parameters.iter_mut().flatten());
    for parameter in parameters.filter(|parameter| parameter.name == "source_id") {
        parameter.schema = Some(source_id_schema().into());
    }
}

#[cfg(test)]
mod admin_tests;
#[cfg(test)]
mod log_context_tests;
#[cfg(test)]
mod log_leak_tests;

#[cfg(test)]
mod openapi_tests;
