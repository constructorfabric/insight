use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL};
use axum::http::{HeaderMap, HeaderValue};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use toolkit_canonical_errors::{CanonicalError, resource_error};

use super::{AppState, data_write};

pub(crate) const MAX_CONCURRENT_WRITES: usize = 64;
pub(crate) const MAX_REQUEST_BODY_BYTES: usize = 1_048_576;

#[resource_error("gts.cf.insight.insight_v3_core.admission.v1~")]
struct AdmissionError;

#[derive(Debug, Clone)]
pub(crate) struct IngestAdmission {
    pub(crate) write_slots: Arc<tokio::sync::Semaphore>,
}

impl IngestAdmission {
    pub(crate) fn new() -> Self {
        Self {
            write_slots: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_WRITES)),
        }
    }
}

#[derive(Debug, Clone)]
struct Gate {
    admission: IngestAdmission,
    state: Arc<AppState>,
}

pub(crate) fn protect(router: Router, admission: IngestAdmission, state: Arc<AppState>) -> Router {
    router
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES))
        .layer(middleware::from_fn_with_state(
            Gate { admission, state },
            authenticate,
        ))
}

fn screen(headers: &HeaderMap) -> Result<(), CanonicalError> {
    if headers.contains_key(AUTHORIZATION) {
        return Ok(());
    }

    Err(unauthenticated())
}

async fn admit_bearer(gate: &Gate, headers: &HeaderMap) -> Result<(), CanonicalError> {
    let admitted = data_write::admit_administrator(&gate.state, headers, admin_only).await?;

    data_write::require_data_write(&admitted, data_write_refused).map(|_| ())
}

async fn authenticate(
    State(gate): State<Gate>,
    headers: HeaderMap,
    request: Request,
    next: Next,
) -> Response {
    if let Err(refusal) = screen(&headers) {
        return no_store(refusal.into_response());
    }
    let Ok(permit) = gate.admission.write_slots.clone().try_acquire_owned() else {
        return no_store(capacity_error().into_response());
    };
    if let Err(refusal) = admit_bearer(&gate, &headers).await {
        return no_store(refusal.into_response());
    }

    // INVARIANT: the permit spans the identity call, body polling, preparation, and ClickHouse I/O.
    let response = next.run(request).await;
    drop(permit);

    no_store(response)
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));

    response
}

fn unauthenticated() -> CanonicalError {
    CanonicalError::unauthenticated()
        .with_reason("BEARER_REQUIRED")
        .create()
}

fn admin_only() -> CanonicalError {
    AdmissionError::permission_denied()
        .with_reason(super::ADMIN_ONLY)
        .create()
}

fn data_write_refused(reason: &'static str) -> CanonicalError {
    AdmissionError::permission_denied()
        .with_reason(reason)
        .create()
}

fn capacity_error() -> CanonicalError {
    AdmissionError::resource_exhausted("Insight v3 Core write API is busy")
        .with_quota_violation("core_writes", "too many concurrent writes")
        .create()
}
