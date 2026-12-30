use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::HeaderValue;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use toolkit_canonical_errors::{CanonicalError, resource_error};

use super::{AppState, Authenticated, data_write};
use crate::v3::domain::access::Caller;

pub(crate) const MAX_CONCURRENT_WRITES: usize = 64;
pub(crate) const MAX_REQUEST_BODY_BYTES: usize = 1_048_576;
pub(crate) const MAX_CONCURRENT_BATCHES: usize = 8;
pub(crate) const MAX_BATCH_BODY_BYTES: usize = 8 * 1_048_576;

#[resource_error("gts.cf.insight.insight_v3_core.admission.v1~")]
struct AdmissionError;

#[derive(Debug, Clone)]
pub(crate) struct IngestAdmission {
    pub(crate) write_slots: Arc<tokio::sync::Semaphore>,
    pub(crate) batch_slots: Arc<tokio::sync::Semaphore>,
}

impl IngestAdmission {
    pub(crate) fn new() -> Self {
        Self {
            write_slots: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_WRITES)),
            batch_slots: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_BATCHES)),
        }
    }
}

#[derive(Debug, Clone)]
struct Gate {
    slots: Arc<tokio::sync::Semaphore>,
    state: Arc<AppState>,
}

pub(crate) fn protect(router: Router, admission: IngestAdmission, state: Arc<AppState>) -> Router {
    gated(router, admission.write_slots, MAX_REQUEST_BODY_BYTES, state)
}

// INVARIANT: batches take slots of their own pool, so raw batch bodies hold at
// most MAX_CONCURRENT_BATCHES * MAX_BATCH_BODY_BYTES; decoded records take more.
pub(crate) fn protect_batch(
    router: Router,
    admission: IngestAdmission,
    state: Arc<AppState>,
) -> Router {
    gated(router, admission.batch_slots, MAX_BATCH_BODY_BYTES, state)
}

fn gated(
    router: Router,
    slots: Arc<tokio::sync::Semaphore>,
    body_bytes: usize,
    state: Arc<AppState>,
) -> Router {
    router
        .layer(DefaultBodyLimit::max(body_bytes))
        .layer(middleware::from_fn_with_state(
            Gate { slots, state },
            authenticate,
        ))
}

fn screen(request: &Request) -> Result<Authenticated, CanonicalError> {
    if !request.headers().contains_key(AUTHORIZATION) {
        return Err(unauthenticated());
    }

    Authenticated::from_parts(request.extensions(), request.headers())
}

async fn admit_bearer(gate: &Gate, auth: &Authenticated) -> Result<Caller, CanonicalError> {
    let admitted = data_write::admit_administrator(&gate.state, auth, admin_only).await?;

    data_write::require_data_write(&admitted, data_write_refused)
}

async fn authenticate(State(gate): State<Gate>, mut request: Request, next: Next) -> Response {
    let auth = match screen(&request) {
        Ok(auth) => auth,
        Err(refusal) => return no_store(refusal.into_response()),
    };
    let Ok(permit) = gate.slots.clone().try_acquire_owned() else {
        return no_store(capacity_error().into_response());
    };
    let caller = match admit_bearer(&gate, &auth).await {
        Ok(caller) => caller,
        Err(refusal) => return no_store(refusal.into_response()),
    };
    request.extensions_mut().insert(caller);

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
