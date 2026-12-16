use std::sync::Arc;

use axum::Json;
use axum::extract::Extension;
use axum::response::IntoResponse;
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;

use super::AppState;
use crate::domain::metric_definitions::listing;

pub async fn list_metric_definitions(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
) -> Result<impl IntoResponse, CanonicalError> {
    let tenant = ctx.subject_tenant_id();
    let response = listing::list_definition_views(
        &state.db,
        tenant,
        state.config.effective(tenant).tenant_metrics_enabled,
    )
    .await?;
    Ok(Json(response))
}
