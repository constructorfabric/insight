use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;
use uuid::Uuid;

use super::AppState;
use super::metric_results::{Requester, metric_results};
use crate::api::error::MetricError;
use crate::domain::metric_results::MetricResultsRequest;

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
