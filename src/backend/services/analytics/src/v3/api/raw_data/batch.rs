use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, QueryRejection};
use axum::extract::{Extension, Query};
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderMap, StatusCode};
use axum::{Json, Router};
use insight_audit::Action;
use serde::{Deserialize, Serialize};
use toolkit::api::{OpenApiRegistry, OperationBuilder, ParamSpec};
use toolkit_canonical_errors::{CanonicalError, Http};
use utoipa::ToSchema;

use super::{RawDataApiError, ingest_error, internal_error, invalid_records, not_ready};
use crate::v3::api::admission::{self, IngestAdmission, MAX_BATCH_BODY_BYTES};
use crate::v3::api::audit::{Audit, DATASET};
use crate::v3::api::{AppState, Authenticated};
use crate::v3::domain::access::Caller;
use crate::v3::domain::dataset_ingest::{Batch, DecodeError, Format, Landed, Submitted, decode};
use crate::v3::domain::definition::DefinitionId;
use crate::v3::store::dataset_tables::Tenant;

pub(crate) const MAX_BATCH_RECORDS: usize = 5_000;
const NDJSON: &str = "application/x-ndjson";

/// One record of a batch. The body is a JSON array of these, or one per line
/// as `application/x-ndjson`.
#[derive(Debug, ToSchema)]
#[expect(
    dead_code,
    reason = "the OpenAPI schema of the body; the domain decodes it"
)]
struct BatchRecord {
    /// The caller's name for the record, unique in the dataset. A record sent
    /// again under the same key is not stored twice.
    key: String,
    raw_data: serde_json::Value,
}

#[derive(Debug, ToSchema)]
#[expect(
    dead_code,
    reason = "the OpenAPI schema of the body; the domain decodes it"
)]
struct BatchRecords(Vec<BatchRecord>);

impl toolkit::api::api_dto::RequestApiDto for BatchRecords {}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct BatchStored {
    received: usize,
    stored: usize,
    duplicates: usize,
}

impl toolkit::api::api_dto::ResponseApiDto for BatchStored {}

impl From<Landed> for BatchStored {
    fn from(landed: Landed) -> Self {
        Self {
            received: landed.received,
            stored: landed.stored,
            duplicates: landed.received - landed.stored,
        }
    }
}

#[derive(Debug, Deserialize)]
struct Target {
    dataset: String,
}

pub(super) fn register_route(
    openapi: &dyn OpenApiRegistry,
    state: Arc<AppState>,
    admission: IngestAdmission,
) -> Router {
    let api = OperationBuilder::post("/v1/raw-data/batch")
        .operation_id("insight_v3_core.raw_data.ingest_batch")
        .summary("Store many raw JSON records in one call")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(
            ParamSpec::query("dataset")
                .description("The dataset the records belong to, which must already be declared")
                .param_type("string")
                .required(true),
        )
        .json_request::<BatchRecords>(
            openapi,
            &format!(
                "Up to {MAX_BATCH_RECORDS} records as a JSON array, or one per line as {NDJSON}"
            ),
        )
        .allow_content_types(&["application/json", NDJSON])
        .json_response_with_schema::<BatchStored>(
            openapi,
            StatusCode::OK,
            "How many records were new and how many were stored before",
        )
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
        .handler(ingest_batch)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()))
        .layer(axum::middleware::map_response(
            insight_http_retry_after::retry_after_header,
        ));

    admission::protect_batch(api, admission, state)
}

async fn ingest_batch(
    Extension(state): Extension<Arc<AppState>>,
    Extension(caller): Extension<Caller>,
    auth: Authenticated,
    target: Result<Query<Target>, QueryRejection>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<BatchStored>, CanonicalError> {
    let Ok(Query(target)) = target else {
        return Err(no_dataset_named());
    };
    let dataset = DefinitionId::parse(&target.dataset).map_err(|_| not_ready(&target.dataset))?;
    let format = format_of(&headers)?;
    let body = body.map_err(|error| body_rejection(&error))?;

    let submitted = decoded(format, body).await?;
    let batch = Batch::parse(submitted, MAX_BATCH_RECORDS)
        .map_err(|refused| invalid_records(&refused.to_string()))?;

    let landed = state
        .of(caller.tenant)
        .dataset_ingest()
        .receive_batch(Tenant::from(caller.tenant), &dataset, batch)
        .await
        .map_err(|error| ingest_error(&dataset, error))?;
    Audit::of_request(&state, &auth, caller).emit(
        Action::DatasetRecordsIngested,
        insight_audit::Target::new(DATASET, dataset.as_str()),
        serde_json::json!({ "received": landed.received, "stored": landed.stored }),
    );

    Ok(Json(landed.into()))
}

async fn decoded(format: Format, body: Bytes) -> Result<Vec<Submitted>, CanonicalError> {
    let decoding = tokio::task::spawn_blocking(move || decode(format, &body));

    let Ok(decoded) = decoding.await else {
        tracing::error!("the decode of a batch body stopped before its end");
        return Err(internal_error());
    };

    decoded.map_err(|error| undecodable(&error))
}

fn format_of(headers: &HeaderMap) -> Result<Format, CanonicalError> {
    headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(Format::of_content_type)
        .ok_or_else(unsupported_media_type)
}

fn body_rejection(error: &BytesRejection) -> CanonicalError {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        return RawDataApiError::invalid_argument()
            .with_field_violation(
                "body",
                format!("Request body exceeds {MAX_BATCH_BODY_BYTES} bytes"),
                "TOO_LARGE",
            )
            .with_override(Http::status_code(413))
            .create();
    }

    RawDataApiError::invalid_argument()
        .with_field_violation("body", "The request body could not be read", "INVALID")
        .create()
}

fn unsupported_media_type() -> CanonicalError {
    RawDataApiError::invalid_argument()
        .with_field_violation(
            "body",
            format!("Content-Type must be application/json or {NDJSON}"),
            "INVALID",
        )
        .with_override(Http::status_code(415))
        .create()
}

fn undecodable(error: &DecodeError) -> CanonicalError {
    RawDataApiError::invalid_argument()
        .with_field_violation("body", error.to_string(), "INVALID")
        .create()
}

fn no_dataset_named() -> CanonicalError {
    RawDataApiError::invalid_argument()
        .with_field_violation("dataset", "Name the dataset as ?dataset=<name>", "REQUIRED")
        .create()
}

#[cfg(test)]
mod tests;
