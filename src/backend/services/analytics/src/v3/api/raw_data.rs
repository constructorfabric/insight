use std::sync::Arc;

use axum::extract::{Extension, rejection::JsonRejection};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde::Deserialize;
use toolkit::api::{OpenApiRegistry, OperationBuilder};
use toolkit_canonical_errors::{CanonicalError, Http, resource_error};
use utoipa::ToSchema;

use super::AppState;
use super::admission::{self, IngestAdmission};
use crate::v3::domain::dataset_ingest::IngestError;
use crate::v3::domain::definition::DefinitionId;
use crate::v3::store::dataset_tables::Tenant;

const READ_ONLY_RETRY_AFTER_SECS: u64 = 1;
#[resource_error("gts.cf.insight.insight_v3_core.raw_data.v1~")]
struct RawDataApiError;

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct RawDataRequest {
    /// The dataset this record belongs to, which must already be declared.
    dataset: String,
    raw_data: serde_json::Value,
}

impl toolkit::api::api_dto::RequestApiDto for RawDataRequest {}

pub(crate) fn register_routes(
    host_router: Router,
    openapi: &dyn OpenApiRegistry,
    state: Arc<AppState>,
    admission: IngestAdmission,
) -> Router {
    let api = OperationBuilder::post("/v1/raw-data")
        .operation_id("insight_v3_core.raw_data.ingest")
        .summary("Store raw JSON data")
        .authenticated()
        .no_license_required()
        .exposed()
        .json_request::<RawDataRequest>(openapi, "The dataset name and the record")
        .no_content_response(StatusCode::NO_CONTENT, "Raw data stored")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_413(openapi)
        .error_415(openapi)
        .error_429(openapi)
        .error_500(openapi)
        .error_503(openapi)
        .error_504(openapi)
        .handler(ingest_raw_data)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()));

    let batch = batch::register_route(openapi, state.clone(), admission.clone());

    host_router
        .merge(admission::protect(api, admission, state))
        .merge(batch)
}

async fn ingest_raw_data(
    Extension(state): Extension<Arc<AppState>>,
    Extension(caller): Extension<crate::v3::domain::access::Caller>,
    body: Result<Json<RawDataRequest>, JsonRejection>,
) -> Result<Response, CanonicalError> {
    let Json(request) = body.map_err(|error| request_rejection(&error))?;
    let dataset = DefinitionId::parse(&request.dataset).map_err(|_| not_ready(&request.dataset))?;

    state
        .of(caller.tenant)
        .dataset_ingest()
        .receive(Tenant::from(caller.tenant), &dataset, &request.raw_data)
        .await
        .map_err(|error| ingest_error(&dataset, error))?;

    Ok(StatusCode::NO_CONTENT.into_response())
}

fn request_rejection(error: &JsonRejection) -> CanonicalError {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        return RawDataApiError::invalid_argument()
            .with_field_violation("body", "Request body exceeds the limit", "TOO_LARGE")
            .with_override(Http::status_code(413))
            .create();
    }
    if error.status() == StatusCode::UNSUPPORTED_MEDIA_TYPE {
        return RawDataApiError::invalid_argument()
            .with_field_violation("body", "Content-Type must be application/json", "INVALID")
            .with_override(Http::status_code(415))
            .create();
    }

    RawDataApiError::invalid_argument()
        .with_field_violation(
            "body",
            "Expected a JSON object containing dataset and raw_data",
            "INVALID",
        )
        .create()
}

fn not_ready(named: &str) -> CanonicalError {
    RawDataApiError::not_found(format!(
        "no dataset named `{named}` is ready to take records"
    ))
    .with_resource(named)
    .create()
}

fn ingest_error(dataset: &DefinitionId, error: IngestError) -> CanonicalError {
    if let Some(quota) = error.spent_quota() {
        return insight_http_retry_after::quota_refusal("dataset_ingest", quota.retry_after());
    }

    match error {
        IngestError::NotReady => not_ready(dataset.as_str()),
        IngestError::Table(crate::v3::store::dataset_tables::DatasetTableError::Timeout) => {
            RawDataApiError::deadline_exceeded("the record could not be stored in time").create()
        }
        IngestError::Table(crate::v3::store::dataset_tables::DatasetTableError::ReadOnly) => {
            read_only_replica()
        }
        IngestError::Unreadable(source) => {
            tracing::error!(error = ?source, "a record could not be read");
            internal_error()
        }
        IngestError::Table(source) => {
            tracing::error!(error = ?source, "a record could not be stored");
            internal_error()
        }
        IngestError::Store(source) => {
            tracing::error!(error = ?source, "the dataset store did not answer");
            internal_error()
        }

        IngestError::Batch(refused) => invalid_records(&refused.to_string()),

        IngestError::Interrupted => {
            tracing::error!("the preparation of a batch stopped before its end");
            internal_error()
        }
    }
}

fn read_only_replica() -> CanonicalError {
    tracing::warn!(
        "Insert into a dataset table failed: the replica holds the table read-only. The caller retries in 1 s."
    );
    CanonicalError::service_unavailable()
        .with_retry_after_seconds(READ_ONLY_RETRY_AFTER_SECS)
        .with_detail(
            "the dataset table does not take records yet; send the same request again in 1 s",
        )
        .create()
}

fn invalid_records(why: &str) -> CanonicalError {
    RawDataApiError::invalid_argument()
        .with_field_violation("records", why, "INVALID")
        .create()
}

fn internal_error() -> CanonicalError {
    CanonicalError::internal("the record could not be stored").create()
}

mod batch;

#[cfg(test)]
mod tests;
