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
