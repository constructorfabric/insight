use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::Extension;
use axum::http::{HeaderMap, StatusCode};
use toolkit::api::{OpenApiRegistry, OperationBuilder};
use toolkit_canonical_errors::CanonicalError;

use super::error::ConnectorCatalogError;
use super::{ADMIN_ONLY, AppState, require_admin};
use crate::domain::connector_catalog::ConnectorCatalog;

pub(super) fn register(router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    OperationBuilder::get("/v1/connector-catalog")
        .operation_id("connectors_api.catalog.list")
        .summary("Predefined connectors and the form fields of each (admin)")
        .authenticated()
        .no_license_required()
        .json_response_with_schema::<ConnectorCatalog>(
            openapi,
            StatusCode::OK,
            "Every connector that an admin can add, ordered by name",
        )
        .standard_errors(openapi)
        .handler(list)
        .register(router, openapi)
}

async fn list(
    Extension(state): Extension<Arc<AppState>>,
    Extension(catalog): Extension<Arc<ConnectorCatalog>>,
    headers: HeaderMap,
) -> Result<Json<ConnectorCatalog>, CanonicalError> {
    require_admin(&state, &headers, admin_only).await?;
    Ok(Json(ConnectorCatalog::clone(&catalog)))
}

fn admin_only() -> CanonicalError {
    ConnectorCatalogError::permission_denied()
        .with_reason(ADMIN_ONLY)
        .create()
}

#[cfg(test)]
mod tests;
