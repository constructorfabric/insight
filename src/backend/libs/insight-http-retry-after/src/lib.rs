//! The canonical error crate keeps the retry hint of `resource_exhausted` in
//! the problem body and sends the `Retry-After` header for
//! `service_unavailable` only. [`retry_after_header`] copies the hint of a 429
//! into the header, so a client backs off without parsing the body.

use std::time::Duration;

use axum::body::{Body, HttpBody, to_bytes};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use serde::Deserialize;
use toolkit_canonical_errors::{CanonicalError, resource_error};

/// A problem body is a few hundred bytes. A 429 body of unknown or larger size
/// passes unchanged.
const MAX_PROBLEM_BYTES: usize = 64 * 1024;
const PROBLEM_JSON: &str = "application/problem+json";

#[derive(Debug, Deserialize)]
struct Problem {
    #[serde(default)]
    context: Context,
}

#[derive(Debug, Default, Deserialize)]
struct Context {
    #[serde(default)]
    violations: Vec<Violation>,
}

#[derive(Debug, Deserialize)]
struct Violation {
    retry_after_seconds: Option<u64>,
}

#[resource_error("gts.cf.insight.warehouse.quota.v1~")]
pub struct WarehouseQuotaError;

/// 429 for a read that the warehouse quota of the tenant refused. The retry
/// hint is the quota interval, after which the bucket is full again.
pub fn quota_refusal(operation: &str, retry_after: Duration) -> CanonicalError {
    tracing::warn!(
        operation,
        retry_after_secs = retry_after.as_secs(),
        "The warehouse refused a read: the quota of the tenant is spent."
    );
    WarehouseQuotaError::resource_exhausted("Insight reached its usage limit. Try again later.")
        .with_quota_violation(operation, "the quota interval of the tenant is spent")
        .with_quota_violation_retry_after_seconds(retry_after.as_secs())
        .create()
}

/// Sets `Retry-After` on a 429 problem to the longest retry hint of its quota
/// violations. Use it with `axum::middleware::map_response`.
pub async fn retry_after_header(response: Response) -> Response {
    if !needs_header(&response) {
        return response;
    }

    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_PROBLEM_BYTES).await else {
        tracing::warn!("Read of a 429 problem body failed. The response has no body.");
        return Response::from_parts(parts, Body::empty());
    };
    if let Some(seconds) = longest_hint(&bytes) {
        parts
            .headers
            .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
    }
    Response::from_parts(parts, Body::from(bytes))
}

fn needs_header(response: &Response) -> bool {
    response.status() == StatusCode::TOO_MANY_REQUESTS
        && !response.headers().contains_key(header::RETRY_AFTER)
        && response
            .body()
            .size_hint()
            .upper()
            .is_some_and(|bytes| bytes <= MAX_PROBLEM_BYTES as u64)
        && response
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|value| value.as_bytes().starts_with(PROBLEM_JSON.as_bytes()))
}

fn longest_hint(body: &[u8]) -> Option<u64> {
    let problem: Problem = serde_json::from_slice(body).ok()?;
    problem
        .context
        .violations
        .iter()
        .filter_map(|violation| violation.retry_after_seconds)
        .max()
}

#[cfg(test)]
mod tests;
