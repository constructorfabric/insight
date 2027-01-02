//! What the host binary gives the gear in process, through the toolkit `ClientHub`.

use async_trait::async_trait;
use serde_json::Value;
use toolkit_canonical_errors::CanonicalError;
use uuid::Uuid;

/// The built-in metric results of the host, read as a service of `tenant`.
///
/// `request` and the answer are the JSON bodies of analytics `POST /v1/metric-results`.
#[async_trait]
pub trait MetricResults: Send + Sync {
    /// Compute the metrics of `request` for `tenant`.
    ///
    /// # Errors
    /// Returns the error analytics answers for the request.
    async fn metric_results(&self, tenant: Uuid, request: Value) -> Result<Value, CanonicalError>;
}

#[derive(Clone)]
pub(crate) struct Host(std::sync::Arc<toolkit::ClientHub>);

impl Host {
    pub(crate) fn new(hub: std::sync::Arc<toolkit::ClientHub>) -> Self {
        Self(hub)
    }

    pub(crate) fn metric_results(&self) -> Option<std::sync::Arc<dyn MetricResults>> {
        self.0.try_get::<dyn MetricResults>()
    }

    pub(crate) fn ai_model(&self) -> Option<std::sync::Arc<dyn AiModel>> {
        self.0.try_get::<dyn AiModel>()
    }
}

impl Default for Host {
    fn default() -> Self {
        Self::new(std::sync::Arc::new(toolkit::ClientHub::new()))
    }
}

impl std::fmt::Debug for Host {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Host").finish_non_exhaustive()
    }
}

/// Why the host did not answer a model call.
#[derive(Debug, thiserror::Error)]
pub enum AiCallError {
    /// AI assistance is off for the tenant.
    #[error("AI assistance is off for this tenant")]
    Disabled,
    /// The deployment has no Anthropic key.
    #[error("this deployment has no Anthropic key")]
    NoKey,
    /// Every slot for a model call is in use.
    #[error("every model call slot is in use")]
    Busy,
    /// The upstream refused the key.
    #[error("the upstream refused the Anthropic key")]
    TokenRejected,
    /// The upstream is overloaded or down.
    #[error("the model is unavailable")]
    Unavailable,
    /// The upstream did not answer in time.
    #[error("the model did not answer in time")]
    Timeout,
    /// The call failed for another reason.
    #[error("the model call failed")]
    Failed,
}

/// The model of the host, called for `tenant` with the key, model and limits of the host.
#[async_trait]
pub trait AiModel: Send + Sync {
    /// Send one Anthropic Messages request. The host sets `model`; `request` holds the rest.
    ///
    /// # Errors
    /// Returns why the host did not answer.
    async fn messages(&self, tenant: Uuid, request: Value) -> Result<Value, AiCallError>;
}
