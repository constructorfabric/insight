use std::sync::Arc;

use axum::extract::Request;
use axum::http::header;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde::Deserialize;
use toolkit_security::SecurityContext;
use toolkit_security::crypto::mac::HmacSha256;
use uuid::Uuid;

use super::error::ApiError;

const AUDIENCE: &str = "git-cli-proxy";
const ALGORITHM: &str = "HS256";
const SUBJECT_TYPE: &str = "service";

#[derive(Debug, Clone)]
pub struct TokenScope {
    pub security: SecurityContext,
    pub source_id: String,
}

#[derive(Clone)]
pub struct ProxyAuth {
    key: Arc<HmacSha256>,
}

#[derive(Deserialize)]
struct TokenHeader {
    alg: String,
}

#[derive(Deserialize)]
struct TokenClaims {
    aud: String,
    tenant_id: Uuid,
    source_id: String,
}

impl ProxyAuth {
    pub fn new(signing_key: &str) -> anyhow::Result<Self> {
        let key = HmacSha256::new(signing_key.as_bytes())
            .map_err(|e| anyhow::anyhow!("proxy_token is not a usable HMAC key: {e}"))?;
        Ok(Self { key: Arc::new(key) })
    }

    // SAFETY: the tenant and the source come only from claims under a verified
    // signature; no request header can name them.
    fn verify(&self, token: &str) -> Option<TokenScope> {
        let (signed, signature) = token.rsplit_once('.')?;
        let (header, claims) = signed.split_once('.')?;
        let signature = B64.decode(signature).ok()?;
        self.key.verify(signed.as_bytes(), &signature).ok()?;

        let header: TokenHeader = serde_json::from_slice(&B64.decode(header).ok()?).ok()?;
        let claims: TokenClaims = serde_json::from_slice(&B64.decode(claims).ok()?).ok()?;
        if header.alg != ALGORITHM || claims.aud != AUDIENCE || claims.source_id.trim().is_empty() {
            return None;
        }

        let security = SecurityContext::builder()
            .subject_id(Uuid::nil())
            .subject_type(SUBJECT_TYPE)
            .subject_tenant_id(claims.tenant_id)
            .build()
            .ok()?;
        Some(TokenScope {
            security,
            source_id: claims.source_id,
        })
    }
}

pub async fn require_bearer(
    axum::extract::State(auth): axum::extract::State<ProxyAuth>,
    mut request: Request,
    next: Next,
) -> Response {
    let scope = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(|token| auth.verify(token));
    let Some(scope) = scope else {
        return ApiError::ProxyTokenRejected.into_response();
    };
    request.extensions_mut().insert(scope);
    next.run(request).await
}

#[cfg(test)]
pub(crate) fn mint(signing_key: &str, header: &str, claims: &str) -> String {
    let Ok(key) = HmacSha256::new(signing_key.as_bytes()) else {
        panic!("test key must be usable")
    };
    let signed = format!("{}.{}", B64.encode(header), B64.encode(claims));
    let Ok(tag) = key.sign(signed.as_bytes()) else {
        panic!("test signing must work")
    };
    format!("{signed}.{}", B64.encode(tag))
}

#[cfg(test)]
pub(crate) fn scope_token(signing_key: &str, tenant: Uuid, source: &str) -> String {
    mint(
        signing_key,
        r#"{"alg":"HS256","typ":"JWT"}"#,
        &format!(r#"{{"aud":"git-cli-proxy","source_id":"{source}","tenant_id":"{tenant}"}}"#),
    )
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::routing::get;
    use axum::{Extension, Router};
    use tower::ServiceExt;

    use super::*;

    const KEY: &str = "s3cret-signing-key";
    const TENANT_A: Uuid = Uuid::from_u128(0xa);
    const TENANT_B: Uuid = Uuid::from_u128(0xb);

    fn app(key: &str) -> Router {
        let Ok(auth) = ProxyAuth::new(key) else {
            panic!("test key must be usable")
        };
        Router::new()
            .route(
                "/v1/ping",
                get(|Extension(scope): Extension<TokenScope>| async move {
                    format!("{}/{}", scope.security.subject_tenant_id(), scope.source_id)
                }),
            )
            .layer(axum::middleware::from_fn_with_state(auth, require_bearer))
    }

    async fn call(auth_header: Option<&str>, forged: &[(&str, &str)]) -> (StatusCode, String) {
        let mut builder = Request::builder().uri("/v1/ping");
        if let Some(h) = auth_header {
            builder = builder.header("authorization", h);
        }
        for (name, value) in forged {
            builder = builder.header(*name, *value);
        }
        let request = builder.body(Body::empty()).unwrap_or_default();
        let response = match app(KEY).oneshot(request).await {
            Ok(response) => response,
            Err(never) => match never {},
        };
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap_or_default();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    fn claims(tenant: &str, source: Option<&str>) -> String {
        match source {
            Some(source) => format!(
                r#"{{"aud":"git-cli-proxy","source_id":"{source}","tenant_id":"{tenant}"}}"#
            ),
            None => format!(r#"{{"aud":"git-cli-proxy","tenant_id":"{tenant}"}}"#),
        }
    }

    #[tokio::test]
    async fn the_tenant_and_source_come_from_the_token_not_from_headers() {
        let bearer = format!("Bearer {}", scope_token(KEY, TENANT_A, "main"));
        let forged_tenant = TENANT_B.to_string();

        let (status, scope) = call(
            Some(&bearer),
            &[("x-tenant-id", &forged_tenant), ("x-source-id", "other")],
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            scope,
            format!("{TENANT_A}/main"),
            "forged x-tenant-id and x-source-id must not win"
        );
    }

    #[test]
    fn accepts_the_token_reconcile_mints() {
        // INVARIANT: the same vector is in reconcile-connectors tests/test_git_proxy_injection.py.
        const RECONCILE_TOKEN: &str = concat!(
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
            ".eyJhdWQiOiJnaXQtY2xpLXByb3h5Iiwic291cmNlX2lkIjoibWFpbiIsInRlbmFudF9pZCI6IjBmNmIzYzJlLTVkNGEtNGU3Yi05YzFkLTJhM2I0YzVkNmU3ZiJ9",
            ".FvkoegujiARqDHR3U0eeJKY43cj1RDT8Nx291qa_ovo",
        );
        let Ok(auth) = ProxyAuth::new("example-signing-key") else {
            panic!("test key must be usable")
        };

        let scope = auth
            .verify(RECONCILE_TOKEN)
            .map(|scope| (scope.security.subject_tenant_id(), scope.source_id));

        assert_eq!(
            scope,
            Uuid::parse_str("0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f")
                .ok()
                .map(|tenant| (tenant, "main".to_owned()))
        );
    }

    #[tokio::test]
    async fn rejects_missing_wrong_and_malformed_credentials() {
        let hs256 = r#"{"alg":"HS256"}"#;
        let a = TENANT_A.to_string();
        let valid = scope_token(KEY, TENANT_A, "main");
        let other_key = scope_token("another-signing-key", TENANT_A, "main");
        let wrong_aud = mint(
            KEY,
            hs256,
            &format!(r#"{{"aud":"analytics","source_id":"main","tenant_id":"{a}"}}"#),
        );
        let wrong_alg = mint(KEY, r#"{"alg":"none"}"#, &claims(&a, Some("main")));
        let not_uuid = mint(KEY, hs256, &claims("tenant-1", Some("main")));
        let no_tenant = mint(KEY, hs256, r#"{"aud":"git-cli-proxy","source_id":"main"}"#);
        let no_source = mint(KEY, hs256, &claims(&a, None));
        let blank_source = mint(KEY, hs256, &claims(&a, Some("  ")));
        let (signed, signature) = valid.rsplit_once('.').unwrap_or_default();
        let swapped = |claims: &str| {
            format!(
                "{}.{}.{signature}",
                signed.split_once('.').unwrap_or_default().0,
                B64.encode(claims)
            )
        };
        let to_tenant_b = swapped(&claims(&TENANT_B.to_string(), Some("main")));
        let to_other_source = swapped(&claims(&a, Some("other")));

        let cases: Vec<(&str, Option<String>)> = vec![
            ("no header", None),
            ("the signing key itself", Some(format!("Bearer {KEY}"))),
            (
                "signed with another key",
                Some(format!("Bearer {other_key}")),
            ),
            ("other audience", Some(format!("Bearer {wrong_aud}"))),
            ("other algorithm", Some(format!("Bearer {wrong_alg}"))),
            ("tenant is not a UUID", Some(format!("Bearer {not_uuid}"))),
            ("no tenant claim", Some(format!("Bearer {no_tenant}"))),
            ("no source claim", Some(format!("Bearer {no_source}"))),
            ("blank source", Some(format!("Bearer {blank_source}"))),
            (
                "claims swapped to tenant B",
                Some(format!("Bearer {to_tenant_b}")),
            ),
            (
                "claims swapped to another source",
                Some(format!("Bearer {to_other_source}")),
            ),
            ("wrong scheme", Some(format!("Basic {valid}"))),
            ("empty bearer", Some("Bearer ".to_owned())),
        ];
        for (name, header_value) in cases {
            let (status, _) = call(header_value.as_deref(), &[]).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "case: {name}");
        }
    }
}
