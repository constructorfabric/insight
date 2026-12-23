use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use jsonwebtoken::errors::ErrorKind;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode_header};
use serde::Deserialize;
use tokio::sync::{Mutex, RwLock};

use crate::domain::access::TenantId;

#[cfg(test)]
mod tests;

const MAX_JWKS_BYTES: usize = 1024 * 1024;
const JWKS_REFRESH_COOLDOWN: Duration = Duration::from_secs(5);

pub(crate) const MCP_SCOPE: &str = "mcp:author";

pub(crate) const MCP_PATH: &str = "/mcp/v3";

const PERSON_SUBJECT_TYPES: [&str; 2] = ["user", "api_token"];

#[derive(Debug, Deserialize)]
pub(crate) struct McpAccessClaims {
    sub: String,
    tenant_id: String,
    roles: String,
    sub_type: String,
    #[serde(rename = "sid")]
    _sid: String,
    iss: String,
    aud: String,
    scope: String,
    iat: u64,
    exp: u64,
    #[serde(rename = "jti")]
    _jti: String,
}

#[derive(Debug, Clone)]
pub(crate) struct McpAdministrator(pub(crate) String);

/// The tenant the verified MCP token names.
#[derive(Debug, Clone)]
pub(crate) struct McpTenant(pub(crate) String);

#[derive(Debug, Clone, Copy)]
pub(crate) struct McpDataWrite;

impl McpAccessClaims {
    pub(crate) fn may_write_data(&self) -> bool {
        crate::domain::data_write::may_write_data(&self.sub_type, self.scope.split_whitespace())
    }
}

#[derive(Debug)]
pub(crate) enum AuthFailure {
    Unauthorized,
    InsufficientScope,
    Unavailable,
}

#[derive(Clone)]
pub(crate) struct TokenVerifier {
    inner: Arc<TokenVerifierInner>,
}

impl std::fmt::Debug for TokenVerifier {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TokenVerifier")
            .field("issuer", &self.inner.issuer)
            .finish_non_exhaustive()
    }
}

struct TokenVerifierInner {
    issuer: String,
    public_url: url::Url,
    jwks_url: String,
    client: reqwest::Client,
    jwks: RwLock<Option<JwkSet>>,
    jwks_refresh: Mutex<JwksRefresh>,
}

#[derive(Default)]
struct JwksRefresh {
    last_attempt: Option<Instant>,
}

impl TokenVerifier {
    pub(crate) fn new(
        public_url: &str,
        jwks_url: &str,
        allow_insecure_private_network: bool,
    ) -> anyhow::Result<Self> {
        validate_public_url(public_url, allow_insecure_private_network)?;
        let issuer = public_url.trim_end_matches('/').to_owned();
        let jwks_url = if jwks_url.trim().is_empty() {
            format!("{issuer}/.well-known/jwks.json")
        } else {
            jwks_url.trim().to_owned()
        };
        let client = insight_http_client::client_builder()?
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(5))
            .build()?;

        Ok(Self {
            inner: Arc::new(TokenVerifierInner {
                public_url: url::Url::parse(public_url)?,
                jwks_url,
                issuer,
                client,
                jwks: RwLock::new(None),
                jwks_refresh: Mutex::new(JwksRefresh::default()),
            }),
        })
    }

    pub(crate) async fn verify(
        &self,
        token: &str,
        request_host: &str,
    ) -> Result<McpAccessClaims, AuthFailure> {
        let header = decode_header(token).map_err(|_| AuthFailure::Unauthorized)?;
        if header.alg != Algorithm::ES256 {
            return Err(AuthFailure::Unauthorized);
        }

        let kid = header.kid.ok_or(AuthFailure::Unauthorized)?;
        let mut jwks = self.cached_jwks().await?;
        if jwks.find(&kid).is_none() {
            jwks = self.refresh_jwks(Some(&kid)).await?;
        }
        let jwk = jwks.find(&kid).ok_or(AuthFailure::Unauthorized)?;
        let key = DecodingKey::from_jwk(jwk).map_err(|_| AuthFailure::Unauthorized)?;

        let mut validation = Validation::new(Algorithm::ES256);
        validation.set_issuer(&[self.inner.issuer.as_str()]);
        let audience = self
            .audience_on(request_host)
            .ok_or(AuthFailure::Unauthorized)?;
        validation.set_audience(&[audience.as_str()]);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        let claims = toolkit_security::jwt::decode::<McpAccessClaims>(token, &key, &validation)
            .map_err(|error| decode_failure(&error))?
            .claims;

        if !PERSON_SUBJECT_TYPES.contains(&claims.sub_type.as_str())
            || claims
                .scope
                .split_whitespace()
                .all(|scope| scope != MCP_SCOPE)
            || claims.roles.split_whitespace().all(|role| role != "admin")
            || claims.iss != self.inner.issuer
            || claims.aud != audience
            || claims.iat > claims.exp
        {
            return Err(AuthFailure::InsufficientScope);
        }

        Ok(claims)
    }

    pub(crate) fn challenge(
        &self,
        status: StatusCode,
        error: &str,
        request_host: &str,
    ) -> Response {
        let origin = self
            .origin_on(request_host)
            .unwrap_or_else(|| self.inner.issuer.clone());
        let value = format!(
            "Bearer resource_metadata=\"{origin}/.well-known/oauth-protected-resource{MCP_PATH}\", scope=\"{MCP_SCOPE}\", error=\"{error}\""
        );

        let mut response = status.into_response();
        if let Ok(value) = HeaderValue::from_str(&value) {
            response.headers_mut().insert(WWW_AUTHENTICATE, value);
        }

        response
    }

    // INVARIANT: the authenticator derives the MCP resource from the Host the same way (`origin_for_host`).
    fn origin_on(&self, request_host: &str) -> Option<String> {
        let mut url = self.inner.public_url.clone();
        let host = request_host
            .trim()
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if !host.is_empty() {
            url.set_host(Some(&host)).ok()?;
        }
        Some(url.origin().ascii_serialization())
    }

    fn audience_on(&self, request_host: &str) -> Option<String> {
        self.origin_on(request_host)
            .map(|origin| format!("{origin}{MCP_PATH}"))
    }

    async fn cached_jwks(&self) -> Result<JwkSet, AuthFailure> {
        if let Some(jwks) = self.inner.jwks.read().await.clone() {
            return Ok(jwks);
        }

        self.refresh_jwks(None).await
    }

    async fn refresh_jwks(&self, expected_kid: Option<&str>) -> Result<JwkSet, AuthFailure> {
        let mut refresh = self.inner.jwks_refresh.lock().await;
        let cached = self.inner.jwks.read().await.clone();

        let cache_satisfies = match expected_kid {
            Some(kid) => cached.as_ref().is_some_and(|jwks| jwks.find(kid).is_some()),
            None => cached.is_some(),
        };
        if cache_satisfies {
            return cached.ok_or(AuthFailure::Unavailable);
        }
        if refresh
            .last_attempt
            .is_some_and(|attempt| attempt.elapsed() < JWKS_REFRESH_COOLDOWN)
        {
            return cached.ok_or(AuthFailure::Unavailable);
        }

        refresh.last_attempt = Some(Instant::now());
        // INVARIANT: holding the gate across the fetch permits one refresh at a time.
        self.fetch_jwks().await
    }

    async fn fetch_jwks(&self) -> Result<JwkSet, AuthFailure> {
        let response = self
            .inner
            .client
            .get(&self.inner.jwks_url)
            .send()
            .await
            .map_err(|error| {
                tracing::warn!(%error, "could not fetch the MCP JWKS");
                AuthFailure::Unavailable
            })?
            .error_for_status()
            .map_err(|error| {
                tracing::warn!(%error, "the MCP JWKS endpoint returned an error");
                AuthFailure::Unavailable
            })?;

        if response
            .content_length()
            .is_some_and(|length| length > MAX_JWKS_BYTES as u64)
        {
            return Err(AuthFailure::Unavailable);
        }

        let bytes = response.bytes().await.map_err(|error| {
            tracing::warn!(%error, "could not read the MCP JWKS response");
            AuthFailure::Unavailable
        })?;
        if bytes.len() > MAX_JWKS_BYTES {
            return Err(AuthFailure::Unavailable);
        }

        let jwks = serde_json::from_slice::<JwkSet>(&bytes).map_err(|error| {
            tracing::warn!(%error, "could not parse the MCP JWKS response");
            AuthFailure::Unavailable
        })?;

        *self.inner.jwks.write().await = Some(jwks.clone());

        Ok(jwks)
    }
}

pub(crate) async fn authenticate(
    State(verifier): State<TokenVerifier>,
    headers: HeaderMap,
    mut request: Request,
    next: Next,
) -> Response {
    let result = match bearer_token(&headers) {
        Some(token) => verifier.verify(token, forwarded_host(&headers)).await,
        None => Err(AuthFailure::Unauthorized),
    };

    match result {
        Ok(claims) => {
            if claims.may_write_data() {
                request.extensions_mut().insert(McpDataWrite);
            }
            request.extensions_mut().insert(McpTenant(claims.tenant_id));
            request
                .extensions_mut()
                .insert(McpAdministrator(claims.sub));
            next.run(request).await
        }
        Err(AuthFailure::Unauthorized) => verifier.challenge(
            StatusCode::UNAUTHORIZED,
            "invalid_token",
            forwarded_host(&headers),
        ),
        Err(AuthFailure::InsufficientScope) => verifier.challenge(
            StatusCode::FORBIDDEN,
            "insufficient_scope",
            forwarded_host(&headers),
        ),
        Err(AuthFailure::Unavailable) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

fn forwarded_host(headers: &HeaderMap) -> &str {
    headers
        .get("x-forwarded-host")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

/// SAFETY: the server works in one tenant (the install tenant) until it
/// reads the tenant per call (#4593). A token of any other tenant is refused.
pub(crate) async fn same_tenant(
    State(tenant): State<TenantId>,
    request: Request,
    next: Next,
) -> Response {
    let named = request
        .extensions()
        .get::<McpTenant>()
        .and_then(|McpTenant(raw)| uuid::Uuid::parse_str(raw).ok())
        .and_then(TenantId::new);
    if named != Some(tenant) {
        tracing::warn!("MCP refused a token of another tenant");
        return StatusCode::FORBIDDEN.into_response();
    }

    next.run(request).await
}

pub(crate) fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .filter(|token| !token.is_empty() && !token.chars().any(char::is_whitespace))
}

pub(crate) fn validate_public_url(
    public_url: &str,
    allow_insecure_private_network: bool,
) -> anyhow::Result<()> {
    let url = url::Url::parse(public_url)?;

    let local_http =
        url.scheme() == "http" && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "::1"));
    let private_http = url.scheme() == "http"
        && allow_insecure_private_network
        && url
            .host_str()
            .and_then(|host| host.parse::<std::net::IpAddr>().ok())
            .is_some_and(|address| match address {
                std::net::IpAddr::V4(address) => address.is_private(),
                std::net::IpAddr::V6(address) => (address.segments()[0] & 0xfe00) == 0xfc00,
            });

    anyhow::ensure!(
        (url.scheme() == "https" || local_http || private_http)
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
            && url.username().is_empty()
            && url.password().is_none(),
        "MCP public URL must be an HTTPS origin or an allowed local HTTP origin"
    );

    Ok(())
}

/// A backend outage is not a bad token: `Provider` means the crypto facade
/// could not run, so the caller gets 503, not 401.
fn decode_failure(error: &jsonwebtoken::errors::Error) -> AuthFailure {
    if matches!(error.kind(), ErrorKind::Provider(_)) {
        tracing::error!(error = %error, "crypto backend unavailable for MCP token");
        AuthFailure::Unavailable
    } else {
        AuthFailure::Unauthorized
    }
}
