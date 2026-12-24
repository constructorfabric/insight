use std::sync::Arc;

use async_trait::async_trait;
use insight_v3_core::host::AiCallError;
use secrecy::ExposeSecret as _;
use serde_json::Value;
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::AppState;
use super::metric_results::{Requester, metric_results};
use crate::api::error::MetricError;
use crate::domain::metric_results::MetricResultsRequest;
use crate::infra::anthropic::AnthropicError;

const SERVICE_SUBJECT_TYPE: &str = "service";

pub(crate) struct V3MetricResults {
    state: Arc<AppState>,
}

impl std::fmt::Debug for V3MetricResults {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("V3MetricResults")
            .finish_non_exhaustive()
    }
}

impl V3MetricResults {
    pub(crate) fn new(state: Arc<AppState>) -> Self {
        Self { state }
    }
}

#[async_trait]
impl insight_v3_core::host::MetricResults for V3MetricResults {
    async fn metric_results(&self, tenant: Uuid, request: Value) -> Result<Value, CanonicalError> {
        let ctx = service_context(tenant)?;
        let request: MetricResultsRequest = serde_json::from_value(request).map_err(|error| {
            MetricError::invalid_argument()
                .with_field_violation("body", error.to_string(), "INVALID")
                .create()
        })?;

        let answer = metric_results(&self.state, &ctx, Requester::Service, request).await?;

        serde_json::to_value(answer).map_err(|error| {
            tracing::error!(%error, "Metric results did not serialize for the v3 gear.");
            CanonicalError::internal("the metric results did not serialize").create()
        })
    }
}

fn service_context(tenant: Uuid) -> Result<SecurityContext, CanonicalError> {
    if tenant.is_nil() {
        return Err(CanonicalError::internal("a service read needs a tenant").create());
    }
    SecurityContext::builder()
        .subject_id(Uuid::now_v7())
        .subject_type(SERVICE_SUBJECT_TYPE)
        .subject_tenant_id(tenant)
        .build()
        .map_err(|error| CanonicalError::internal(error.to_string()).create())
}

pub(crate) struct V3AiModel {
    state: Arc<AppState>,
}

impl std::fmt::Debug for V3AiModel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("V3AiModel").finish_non_exhaustive()
    }
}

impl V3AiModel {
    pub(crate) fn new(state: Arc<AppState>) -> Self {
        Self { state }
    }
}

#[async_trait]
impl insight_v3_core::host::AiModel for V3AiModel {
    async fn messages(&self, tenant: Uuid, mut request: Value) -> Result<Value, AiCallError> {
        let ai_assist = &self.state.config.ai_assist;
        if !self.state.config.effective(tenant).ai_enabled {
            return Err(AiCallError::Disabled);
        }
        if !ai_assist.has_stand_key() {
            return Err(AiCallError::NoKey);
        }
        let token = Zeroizing::new(ai_assist.api_key.expose_secret().trim().to_owned());
        request["model"] = Value::String(ai_assist.model.clone());

        // INVARIANT: the permit is held across the upstream await on purpose: the
        // cap is on calls in flight, the same cap as for explain.
        let Ok(_permit) = self.state.ai_calls.try_acquire() else {
            tracing::warn!("A v3 chat model call was refused. Every in-flight slot is taken.");
            return Err(AiCallError::Busy);
        };

        let answer = self
            .state
            .anthropic
            .messages(&token, &request)
            .await
            .map_err(|error| match error {
                AnthropicError::TokenRejected => AiCallError::TokenRejected,
                AnthropicError::Unavailable => AiCallError::Unavailable,
                AnthropicError::Timeout => AiCallError::Timeout,
                AnthropicError::Failed => AiCallError::Failed,
            })?;

        let usage = &answer["usage"];
        tracing::info!(
            tenant = %tenant,
            model = %ai_assist.model,
            input_tokens = usage["input_tokens"].as_u64().unwrap_or_default(),
            output_tokens = usage["output_tokens"].as_u64().unwrap_or_default(),
            "The v3 chat model call returned an answer."
        );
        Ok(answer)
    }
}

#[cfg(test)]
#[path = "v3_host_tests.rs"]
mod tests;
