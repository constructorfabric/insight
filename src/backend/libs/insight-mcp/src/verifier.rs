use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use jsonwebtoken::errors::ErrorKind;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode_header};
use serde::Deserialize;
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

use crate::grant::{Grant, SubjectType};
use crate::resource::Resource;

#[cfg(test)]
mod tests;

const MAX_JWKS_BYTES: usize = 1024 * 1024;
const JWKS_REFRESH_COOLDOWN: Duration = Duration::from_secs(5);

#[derive(Debug, Deserialize)]
struct McpAccessClaims {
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

#[derive(Debug)]
pub(crate) enum AuthFailure {
    Unauthorized,
    InsufficientScope,
    Unavailable,
}

/// Checks MCP access tokens against the authenticator's signing keys.
#[derive(Clone)]
pub struct TokenVerifier {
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
    /// # Errors
    ///
    /// The public URL is not an origin this server can trust, or the HTTP client does not build.
    pub fn new(
        public_url: &str,
        jwks_url: &str,
        allow_insecure_private_network: bool,
    ) -> anyhow::Result<Self> {
        validate_public_url(public_url, allow_insecure_private_network)?;
        let issuer = public_url.trim_end_matches('/').to_owned();
        let jwks_url = match jwks_url.trim() {
            "" => format!("{issuer}/.well-known/jwks.json"),
            configured => configured.to_owned(),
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

    pub(crate) fn public_host(&self) -> Option<&str> {
        self.inner.public_url.host_str()
    }

    pub(crate) async fn verify(
        &self,
        token: &str,
        request_host: &str,
        resource: Resource,
    ) -> Result<Grant, AuthFailure> {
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
            .audience_on(request_host, resource)
            .ok_or(AuthFailure::Unauthorized)?;
        validation.set_audience(&[audience.as_str()]);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        let claims = toolkit_security::jwt::decode::<McpAccessClaims>(token, &key, &validation)
            .map_err(|error| decode_failure(&error))?
            .claims;

        if claims.iss != self.inner.issuer || claims.aud != audience || claims.iat > claims.exp {
            return Err(AuthFailure::Unauthorized);
        }
        let tenant = Uuid::parse_str(&claims.tenant_id).map_err(|_| AuthFailure::Unauthorized)?;
        let subject_type =
            SubjectType::parse(&claims.sub_type).ok_or(AuthFailure::InsufficientScope)?;

        Grant::new(
            claims.sub,
            subject_type,
            tenant,
            &claims.scope,
            &claims.roles,
        )
        .ok_or(AuthFailure::Unauthorized)
    }

    pub(crate) fn challenge(
        &self,
        status: StatusCode,
        error: &str,
        request_host: &str,
        resource: Resource,
    ) -> Response {
        let origin = self
            .origin_on(request_host)
            .unwrap_or_else(|| self.inner.issuer.clone());
        let value = format!(
            "Bearer resource_metadata=\"{origin}/.well-known/oauth-protected-resource{}\", scope=\"{}\", error=\"{error}\"",
            resource.path, resource.scope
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

    fn audience_on(&self, request_host: &str, resource: Resource) -> Option<String> {
        self.origin_on(request_host)
            .map(|origin| format!("{origin}{}", resource.path))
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
                tracing::warn!(%error, "MCP JWKS fetch failed");
                AuthFailure::Unavailable
            })?
            .error_for_status()
            .map_err(|error| {
                tracing::warn!(%error, "MCP JWKS endpoint returned an error");
                AuthFailure::Unavailable
            })?;

        if response
            .content_length()
            .is_some_and(|length| length > MAX_JWKS_BYTES as u64)
        {
            return Err(AuthFailure::Unavailable);
        }

        let bytes = response.bytes().await.map_err(|error| {
            tracing::warn!(%error, "MCP JWKS response read failed");
            AuthFailure::Unavailable
        })?;
        if bytes.len() > MAX_JWKS_BYTES {
            return Err(AuthFailure::Unavailable);
        }

        let jwks = serde_json::from_slice::<JwkSet>(&bytes).map_err(|error| {
            tracing::warn!(%error, "MCP JWKS response parse failed");
            AuthFailure::Unavailable
        })?;

        *self.inner.jwks.write().await = Some(jwks.clone());

        Ok(jwks)
    }
}

/// # Errors
///
/// The URL is not an HTTPS origin, a loopback HTTP origin, or (when allowed) a private-network HTTP origin.
pub fn validate_public_url(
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

pub(crate) fn forwarded_host(headers: &HeaderMap) -> &str {
    headers
        .get("x-forwarded-host")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

pub(crate) fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    if headers.get_all(AUTHORIZATION).iter().count() != 1 {
        return None;
    }

    headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .filter(|token| !token.is_empty() && !token.chars().any(char::is_whitespace))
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
