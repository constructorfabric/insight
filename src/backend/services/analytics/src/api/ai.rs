pub mod context;
pub mod credentials;
pub mod explain;
pub mod settings;

use std::sync::Arc;

use axum::Json;
use axum::extract::Extension;
use axum::response::IntoResponse;
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;

use super::AppState;
use super::error::AiError;
use crate::config::EffectiveSettings;
use crate::domain::ai::dto::AiConfigResponse;

pub(crate) const ADMIN_ONLY_CONTEXT: &str = "admin role required to write organisation context";
pub(crate) const ADMIN_ONLY_EXPLAIN: &str = "admin role required to ask for an explanation";
pub(crate) const ADMIN_ONLY_PROMPT: &str = "admin role required to write the system prompt";

pub async fn get_ai_config(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
) -> Result<impl IntoResponse, CanonicalError> {
    let settings = state.config.effective(ctx.subject_tenant_id());

    Ok(Json(AiConfigResponse {
        enabled: settings.ai_enabled,
        model: state.config.ai_assist.model.clone(),
        stand_key: state.config.ai_assist.has_stand_key(),
        admin_only: settings.ai_admin_only,
    }))
}

pub(crate) fn ensure_enabled(
    state: &AppState,
    ctx: &SecurityContext,
) -> Result<EffectiveSettings, CanonicalError> {
    let settings = state.config.effective(ctx.subject_tenant_id());
    if settings.ai_enabled {
        return Ok(settings);
    }
    Err(
        AiError::not_found("AI assistance is not enabled for this tenant")
            .with_resource("ai_assist")
            .create(),
    )
}

pub(crate) fn admin_only_context() -> CanonicalError {
    AiError::permission_denied()
        .with_reason(ADMIN_ONLY_CONTEXT)
        .create()
}

pub(crate) fn admin_only_explain() -> CanonicalError {
    AiError::permission_denied()
        .with_reason(ADMIN_ONLY_EXPLAIN)
        .create()
}

pub(crate) fn admin_only_prompt() -> CanonicalError {
    AiError::permission_denied()
        .with_reason(ADMIN_ONLY_PROMPT)
        .create()
}

pub(crate) fn write_error(error: &sea_orm::DbErr, what: &str) -> CanonicalError {
    tracing::error!(error = %error, "AI assist write failed: {what}");
    CanonicalError::internal("failed to store AI assist data").create()
}

pub(crate) fn read_error(error: &sea_orm::DbErr, what: &str) -> CanonicalError {
    tracing::error!(error = %error, "AI assist read failed: {what}");
    CanonicalError::internal("failed to read AI assist data").create()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod live_tests;
