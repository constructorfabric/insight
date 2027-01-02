use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::Method;
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Response};
use axum_extra::extract::cookie::CookieJar;
use toolkit_security::crypto::{constant_time_eq, hash::Sha256};

use crate::api::AppState;
use crate::api::error::SessionError;
use crate::cookie;
use crate::issuers::normalize_host;
use crate::session::SessionRecord;

const EXEMPT_PATHS: &[&str] = &[
    "/auth/oidc/back-channel-logout",
    "/auth/oauth/register",
    "/auth/oauth/token",
    "/auth/oauth/revoke",
    "/auth/token-login",
];

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Pass,
    Forbidden(&'static str),
}

#[derive(Debug)]
struct OriginPolicy<'a, F: Fn(&str) -> bool> {
    allowlist: &'a [String],
    request_host: &'a str,
    is_tenant_host: F,
}

fn verdict<F: Fn(&str) -> bool>(
    header_token: Option<&str>,
    session_token: &str,
    origin: Option<&str>,
    policy: &OriginPolicy<'_, F>,
) -> Verdict {
    if let Some(presented) = header_token {
        if tokens_match(presented, session_token) {
            return Verdict::Pass;
        }
        return Verdict::Forbidden("csrf_token_mismatch");
    }
    if let Some(origin) = origin
        && origin_allowed(origin, policy)
    {
        return Verdict::Pass;
    }
    Verdict::Forbidden("csrf_token_required")
}

// SAFETY: tenant hosts share a site, so SameSite lets a page of tenant B post to
// tenant A. The origin of a tenant host passes on its own host only.
fn origin_allowed<F: Fn(&str) -> bool>(origin: &str, policy: &OriginPolicy<'_, F>) -> bool {
    if !policy.allowlist.iter().any(|allowed| allowed == origin) {
        return false;
    }
    let origin_host = normalize_host(origin.split_once("://").map_or(origin, |(_, host)| host));
    !(policy.is_tenant_host)(&origin_host) || origin_host == normalize_host(policy.request_host)
}

fn tokens_match(presented: &str, expected: &str) -> bool {
    let presented_digest = Sha256::digest(presented.as_bytes());
    let expected_digest = Sha256::digest(expected.as_bytes());
    constant_time_eq(&presented_digest, &expected_digest) && !expected.is_empty()
}

#[expect(
    clippy::result_large_err,
    reason = "the Err is the ready 503 response, not an error type to box"
)]
async fn session_to_protect(
    state: &AppState,
    jar: &CookieJar,
) -> Result<Option<SessionRecord>, Response> {
    let Some(token) = cookie::read(jar) else {
        return Ok(None);
    };
    match state.sessions.resolve_by_token(&token).await {
        Ok(resolved) => Ok(resolved.map(|(_, record)| record)),
        Err(e) => {
            tracing::warn!(error = %e, "csrf: session store unavailable");
            Err(
                toolkit_canonical_errors::CanonicalError::service_unavailable()
                    .with_detail("session store unavailable")
                    .create()
                    .into_response(),
            )
        }
    }
}

pub async fn middleware(
    State(state): State<Arc<AppState>>,
    jar: CookieJar,
    request: Request,
    next: Next,
) -> Response {
    let method = request.method();
    let path = request.uri().path();
    let state_changing = matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    if !state_changing || !path.starts_with("/auth/") || EXEMPT_PATHS.contains(&path) {
        return next.run(request).await;
    }

    let record = match session_to_protect(&state, &jar).await {
        Ok(Some(record)) => record,
        Ok(None) => return next.run(request).await,
        Err(unavailable) => return unavailable,
    };

    let header_token = request
        .headers()
        .get("x-csrf-token")
        .and_then(|v| v.to_str().ok());
    let origin = request
        .headers()
        .get("origin")
        .and_then(|v| v.to_str().ok());
    let policy = OriginPolicy {
        allowlist: &state.cfg.csrf_origins,
        request_host: request
            .headers()
            .get(axum::http::header::HOST)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default(),
        is_tenant_host: |host: &str| {
            state
                .oidc
                .for_host(host)
                .is_some_and(|client| client.host_tenant().is_some())
        },
    };

    match verdict(header_token, &record.csrf_token, origin, &policy) {
        Verdict::Pass => next.run(request).await,
        Verdict::Forbidden(reason) => {
            tracing::warn!(
                target: "audit",
                event = "csrf_rejected",
                person_id = %record.person_id,
                %path,
                reason,
                "state-changing /auth/* request failed CSRF verification"
            );
            SessionError::permission_denied()
                .with_reason(reason)
                .create()
                .into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION_TOKEN: &str = "csrf-abc-123";
    const TENANT_A: &str = "https://tenant-a.example";
    const TENANT_B: &str = "https://tenant-b.example";

    fn flat(allowlist: &[String]) -> OriginPolicy<'_, fn(&str) -> bool> {
        OriginPolicy {
            allowlist,
            request_host: "app.example",
            is_tenant_host: |_| false,
        }
    }

    #[test]
    fn matching_header_token_passes() {
        assert_eq!(
            verdict(Some(SESSION_TOKEN), SESSION_TOKEN, None, &flat(&[])),
            Verdict::Pass
        );
    }

    #[test]
    fn mismatched_header_token_is_forbidden_even_with_allowed_origin() {
        let allow = vec!["https://app.example".to_owned()];
        assert_eq!(
            verdict(
                Some("wrong"),
                SESSION_TOKEN,
                Some("https://app.example"),
                &flat(&allow)
            ),
            Verdict::Forbidden("csrf_token_mismatch")
        );
    }

    #[test]
    fn origin_allowlist_is_the_fallback() {
        let allow = vec!["https://app.example".to_owned()];
        assert_eq!(
            verdict(
                None,
                SESSION_TOKEN,
                Some("https://app.example"),
                &flat(&allow)
            ),
            Verdict::Pass
        );
        assert_eq!(
            verdict(
                None,
                SESSION_TOKEN,
                Some("https://evil.example"),
                &flat(&allow)
            ),
            Verdict::Forbidden("csrf_token_required")
        );
    }

    #[test]
    fn a_tenant_origin_passes_only_on_its_own_host() {
        let allow = vec![
            TENANT_A.to_owned(),
            TENANT_B.to_owned(),
            "https://admin.example".to_owned(),
        ];
        let cases = [
            ("own host", TENANT_A, "tenant-a.example", true),
            (
                "own host with a port",
                TENANT_A,
                "Tenant-A.example:443",
                true,
            ),
            (
                "host of another tenant",
                TENANT_B,
                "tenant-a.example",
                false,
            ),
            (
                "a non-tenant origin on a tenant host",
                "https://admin.example",
                "tenant-a.example",
                true,
            ),
            (
                "unlisted origin on its own host",
                "https://tenant-c.example",
                "tenant-c.example",
                false,
            ),
        ];
        for (case, origin, request_host, passes) in cases {
            let policy = OriginPolicy {
                allowlist: &allow,
                request_host,
                is_tenant_host: |host: &str| host.starts_with("tenant-"),
            };
            let expected = if passes {
                Verdict::Pass
            } else {
                Verdict::Forbidden("csrf_token_required")
            };
            assert_eq!(
                verdict(None, SESSION_TOKEN, Some(origin), &policy),
                expected,
                "case: {case}"
            );
        }
    }

    #[test]
    fn empty_allowlist_fails_closed() {
        assert_eq!(
            verdict(None, SESSION_TOKEN, Some("https://app.example"), &flat(&[])),
            Verdict::Forbidden("csrf_token_required")
        );
        assert_eq!(
            verdict(None, SESSION_TOKEN, None, &flat(&[])),
            Verdict::Forbidden("csrf_token_required")
        );
    }

    #[test]
    fn empty_session_token_never_matches() {
        assert_eq!(
            verdict(Some(""), "", None, &flat(&[])),
            Verdict::Forbidden("csrf_token_mismatch")
        );
    }
}
