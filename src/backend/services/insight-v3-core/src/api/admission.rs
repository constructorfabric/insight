use std::fmt;
use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL};
use axum::http::{HeaderMap, HeaderValue};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use secrecy::{ExposeSecret as _, SecretString};
use toolkit::api::ParamSpec;
use toolkit_canonical_errors::{CanonicalError, resource_error};
use toolkit_security::crypto::{constant_time_eq, hash::Sha256};

use super::{AppState, data_write};
use crate::config::{MAX_INGEST_TOKEN_BYTES, MIN_INGEST_TOKEN_BYTES};

pub(crate) const MAX_CONCURRENT_WRITES: usize = 64;
pub(crate) const MAX_REQUEST_BODY_BYTES: usize = 1_048_576;
pub(crate) const INGEST_TOKEN_HEADER: &str = "x-insight-token";

#[resource_error("gts.cf.insight.insight_v3_core.admission.v1~")]
struct AdmissionError;

#[derive(Debug, Clone)]
pub(crate) struct IngestAdmission {
    verifier: TokenVerifier,
    pub(crate) write_slots: Arc<tokio::sync::Semaphore>,
}

impl IngestAdmission {
    pub(crate) fn new(token: &SecretString) -> Self {
        Self {
            verifier: TokenVerifier::new(token),
            write_slots: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_WRITES)),
        }
    }
}

#[derive(Clone)]
pub(crate) struct TokenVerifier([u8; 32]);

impl TokenVerifier {
    pub(crate) fn new(token: &SecretString) -> Self {
        Self(Sha256::digest(token.expose_secret().as_bytes()))
    }

    pub(crate) fn authorizes(&self, headers: &HeaderMap) -> bool {
        if headers.get_all(INGEST_TOKEN_HEADER).iter().count() != 1 {
            return false;
        }
        let Some(token) = headers
            .get(INGEST_TOKEN_HEADER)
            .and_then(|value| value.to_str().ok())
        else {
            return false;
        };
        if token.len() < MIN_INGEST_TOKEN_BYTES
            || token.len() > MAX_INGEST_TOKEN_BYTES
            || !token.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return false;
        }

        let actual = Sha256::digest(token.as_bytes());
        constant_time_eq(&actual, &self.0)
    }
}

impl fmt::Debug for TokenVerifier {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TokenVerifier(<redacted>)")
    }
}

pub(crate) fn instance_token_parameter() -> ParamSpec {
    ParamSpec::header("X-Insight-Token").required(false).description("Static per-instance token configured on this service; it is not obtained from an authentication endpoint. Omit it when `Authorization` carries the gateway token of an administrator"
                .to_owned(),)
}

#[derive(Debug, Clone)]
struct Gate {
    admission: IngestAdmission,
    state: Arc<AppState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Credential {
    InstanceToken,
    Bearer,
    Absent,
}

fn presented(headers: &HeaderMap) -> Credential {
    if headers.contains_key(INGEST_TOKEN_HEADER) {
        return Credential::InstanceToken;
    }
    if headers.contains_key(AUTHORIZATION) {
        return Credential::Bearer;
    }

    Credential::Absent
}

pub(crate) fn protect(router: Router, admission: IngestAdmission, state: Arc<AppState>) -> Router {
    router
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES))
        .layer(middleware::from_fn_with_state(
            Gate { admission, state },
            authenticate,
        ))
}

fn screen(gate: &Gate, headers: &HeaderMap) -> Result<Credential, CanonicalError> {
    match presented(headers) {
        Credential::InstanceToken => {
            if gate.admission.verifier.authorizes(headers) {
                return Ok(Credential::InstanceToken);
            }
            Err(unauthenticated())
        }

        Credential::Bearer => Ok(Credential::Bearer),

        Credential::Absent => Err(unauthenticated()),
    }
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
    let credential = match screen(&gate, &headers) {
        Ok(credential) => credential,
        Err(refusal) => return no_store(refusal.into_response()),
    };
    let Ok(permit) = gate.admission.write_slots.clone().try_acquire_owned() else {
        return no_store(capacity_error().into_response());
    };
    if credential == Credential::Bearer
        && let Err(refusal) = admit_bearer(&gate, &headers).await
    {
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
        .with_reason("INVALID_INGEST_TOKEN")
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
