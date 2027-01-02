use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jsonwebtoken::{Algorithm, Header};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;
use toolkit_security::crypto::signature::EcdsaP256KeyPair;
use uuid::Uuid;

const DEFAULT_ASSERTION_TTL_SECONDS: u64 = 30;
const REFRESH_AFTER_TTL_FIFTHS: u64 = 4;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
pub struct FetchedToken {
    /// The gateway JWT (no `Bearer ` prefix).
    pub access_token: String,
    /// Seconds until the token expires, as reported by the endpoint.
    pub expires_in: u64,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    expires_in: u64,
}

#[derive(Serialize)]
struct AssertionClaims<'a> {
    iss: &'a str,
    sub: &'a str,
    aud: &'a str,
    jti: String,
    iat: u64,
    exp: u64,
}

#[derive(Clone)]
struct Cached {
    bearer: String,
    refresh_at: u64,
    expires_at: u64,
}

/// Mints assertions, fetches + caches service tokens, and hands out bearers.
pub struct ServiceTokenClient {
    service: String,
    endpoint: String,
    signing: EcdsaP256KeyPair,
    assertion_ttl_seconds: u64,
    http: reqwest::Client,
    cache: RwLock<HashMap<Uuid, Cached>>,
}

impl ServiceTokenClient {
    /// Build a client from a PKCS#8 EC P-256 private-key PEM.
    ///
    /// `service` is the registry name (becomes the assertion `iss`/`sub`);
    /// `endpoint` is the authenticator token endpoint URL (e.g.
    /// `http://authenticator:8093/internal/token`), used verbatim as the POST
    /// target and the assertion `aud`.
    ///
    /// # Errors
    /// Fails when the PEM is not a usable EC private key, or the HTTP client
    /// cannot be built.
    pub fn from_key_pem(
        service: impl Into<String>,
        private_key_pem: &str,
        endpoint: impl Into<String>,
    ) -> Result<Self, CanonicalError> {
        let signing = EcdsaP256KeyPair::from_pkcs8_pem(private_key_pem).map_err(|e| {
            CanonicalError::internal(format!("invalid service private key PEM: {e}")).create()
        })?;
        let http = insight_http_client::client_builder()
            .map_err(|e| {
                CanonicalError::internal(format!("build service-token HTTP client: {e}")).create()
            })?
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|e| {
                CanonicalError::internal(format!("build service-token HTTP client: {e}")).create()
            })?;
        Ok(Self {
            service: service.into(),
            endpoint: endpoint.into(),
            signing,
            assertion_ttl_seconds: DEFAULT_ASSERTION_TTL_SECONDS,
            http,
            cache: RwLock::new(HashMap::new()),
        })
    }

    /// Build a client by reading the private key from `path`.
    ///
    /// # Errors
    /// Fails when the file cannot be read or is not a usable EC private key.
    pub fn from_key_file(
        service: impl Into<String>,
        private_key_path: impl AsRef<std::path::Path>,
        endpoint: impl Into<String>,
    ) -> Result<Self, CanonicalError> {
        let path = private_key_path.as_ref();
        let pem = std::fs::read_to_string(path).map_err(|e| {
            CanonicalError::internal(format!("read service private key {}: {e}", path.display()))
                .create()
        })?;
        Self::from_key_pem(service, &pem, endpoint)
    }

    /// Override the minted-assertion lifetime (seconds). Must stay at or below
    /// the authenticator's cap (60 s by default).
    #[must_use]
    pub fn with_assertion_ttl_seconds(mut self, ttl: u64) -> Self {
        self.assertion_ttl_seconds = ttl;
        self
    }

    /// Mint and sign a fresh RFC 7523 client assertion.
    ///
    /// # Errors
    /// Fails only on an internal signing error.
    pub fn make_assertion(&self) -> Result<String, CanonicalError> {
        let now = now_secs();
        let claims = AssertionClaims {
            iss: &self.service,
            sub: &self.service,
            aud: &self.endpoint,
            jti: Uuid::now_v7().to_string(),
            iat: now,
            exp: now + self.assertion_ttl_seconds,
        };
        toolkit_security::jwt::encode(&Header::new(Algorithm::ES256), &claims, &self.signing)
            .map_err(|e| CanonicalError::internal(format!("sign client assertion: {e}")).create())
    }

    /// Fetch a fresh token (uncached), scoped to the tenant of `ctx`.
    ///
    /// # Errors
    /// Returns `ServiceUnavailable` on a transport failure and `Internal` when
    /// the endpoint answers non-2xx or an undecodable body.
    pub async fn fetch(&self, ctx: &SecurityContext) -> Result<FetchedToken, CanonicalError> {
        let assertion = self.make_assertion()?;
        self.post(&assertion, ctx).await
    }

    /// POST a (possibly externally-minted) assertion to the token endpoint.
    ///
    /// # Errors
    /// As [`fetch`](Self::fetch).
    pub async fn post(
        &self,
        assertion: &str,
        ctx: &SecurityContext,
    ) -> Result<FetchedToken, CanonicalError> {
        let tenant_id = ctx.subject_tenant_id().to_string();
        let form = [
            ("grant_type", "client_credentials"),
            (
                "client_assertion_type",
                "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
            ),
            ("client_assertion", assertion),
            ("tenant_id", tenant_id.as_str()),
        ];

        let resp = self
            .http
            .post(&self.endpoint)
            .form(&form)
            .send()
            .await
            .map_err(|e| {
                CanonicalError::service_unavailable()
                    .with_detail(format!("service-token request failed: {e}"))
                    .create()
            })?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(CanonicalError::internal(format!(
                "service-token endpoint returned {status}: {body}"
            ))
            .create());
        }
        let body: TokenResponse = resp.json().await.map_err(|e| {
            CanonicalError::internal(format!("decode service-token response: {e}")).create()
        })?;
        Ok(FetchedToken {
            access_token: body.access_token,
            expires_in: body.expires_in,
        })
    }

    /// A service bearer for the tenant of `ctx`, ready for an `Authorization`
    /// header (`"Bearer <jwt>"`). Served from a per-tenant cache until 4/5 of the TTL has elapsed, then re-fetched ahead
    /// of expiry; if the refresh fails but the cached token has not truly
    /// expired, the stale-but-valid token is served (resilience across a short
    /// authenticator outage).
    ///
    /// # Errors
    /// As [`fetch`](Self::fetch), when a refresh is needed and both the fetch
    /// and the stale fallback are unavailable.
    pub async fn bearer(&self, ctx: &SecurityContext) -> Result<String, CanonicalError> {
        let key = ctx.subject_tenant_id();

        {
            let cache = self.cache.read().await;
            if let Some(c) = cache.get(&key)
                && now_secs() < c.refresh_at
            {
                return Ok(c.bearer.clone());
            }
        }

        match self.fetch(ctx).await {
            Ok(token) => {
                let bearer = format!("Bearer {}", token.access_token);
                let received_at = now_secs();
                let entry = Cached {
                    bearer: bearer.clone(),
                    refresh_at: refresh_deadline(received_at, token.expires_in),
                    expires_at: received_at + token.expires_in,
                };
                self.cache.write().await.insert(key, entry);
                Ok(bearer)
            }
            Err(e) => {
                let cache = self.cache.read().await;
                if let Some(c) = cache.get(&key)
                    && now_secs() < c.expires_at
                {
                    return Ok(c.bearer.clone());
                }
                Err(e)
            }
        }
    }
}

fn refresh_deadline(received_at: u64, expires_in: u64) -> u64 {
    received_at + expires_in.saturating_mul(REFRESH_AFTER_TTL_FIFTHS) / 5
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_refetched_once_four_fifths_of_its_lifetime_have_passed() {
        for (received_at, expires_in, expected) in [
            (1_000, 100, 1_080),
            (1_000, 0, 1_000),
            (1_000, u64::MAX, 1_000 + u64::MAX / 5),
        ] {
            assert_eq!(
                refresh_deadline(received_at, expires_in),
                expected,
                "received at {received_at}, expires in {expires_in}"
            );
        }
    }
}
