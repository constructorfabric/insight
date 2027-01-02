use std::sync::{Mutex, MutexGuard, PoisonError};

use anyhow::Context as _;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use openidconnect::core::{CoreAuthenticationFlow, CoreClient, CoreProviderMetadata};
use openidconnect::{
    AuthorizationCode, ClientId, ClientSecret, IssuerUrl, Nonce, OAuth2TokenResponse,
    PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope, TokenResponse,
};
use secrecy::{ExposeSecret as _, SecretString};
use tokio::time::Instant;
use uuid::Uuid;

use crate::config::{HostIdpConfig, IdpConfig, LoginSource, LoginSources, ResolveBy};
use crate::identity::IdpIdentity;

pub(crate) const IDP_HTTP_TIMEOUT_SECS: u64 = 10;
const REFRESH_METADATA_MAX_AGE_SECS: u64 = 900;

pub struct AuthorizeStart {
    pub url: String,
    pub state: String,
    pub nonce: String,
    pub pkce_verifier: String,
}

pub struct AuthenticatedIdp {
    pub identity: IdpIdentity,
    pub issuer: String,
    pub idp_sid: Option<String>,
    pub id_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: Option<u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum ExchangeError {
    #[error("oidc code exchange / id_token validation failed: {0:#}")]
    Exchange(anyhow::Error),
    #[error("the id_token names no login this install resolves: {0:#}")]
    UnresolvableLogin(anyhow::Error),
    #[error("the id_token tenant claim is missing or is not a UUID")]
    InvalidTenant { sub: String },
}

struct VerifiedLogin {
    sub: String,
    issuer: String,
    email: String,
    id_token: String,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
}

#[derive(Debug)]
pub enum RefreshOutcome {
    Refreshed {
        new_refresh_token: Option<String>,
        expires_in: Option<u64>,
    },
    InvalidGrant(String),
    Transient(String),
}

pub fn build_http(idp: &IdpConfig) -> anyhow::Result<reqwest::Client> {
    let builder = match &idp.extra_ca_cert_path {
        None => insight_http_client::client_builder()?,
        Some(extra_ca_cert_path) => {
            let pem = std::fs::read(extra_ca_cert_path)
                .with_context(|| format!("read extra_ca_cert_path {extra_ca_cert_path:?}"))?;
            insight_http_client::client_builder_with_extra_roots(&pem).with_context(|| {
                format!("load PEM cert bundle from extra_ca_cert_path {extra_ca_cert_path:?}")
            })?
        }
    };
    // Do not follow redirects: SSRF-safety guidance from the openidconnect docs.
    builder
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(IDP_HTTP_TIMEOUT_SECS))
        .connect_timeout(std::time::Duration::from_secs(5))
        .build()
        .context("build OIDC HTTP client")
}

pub struct OidcClient {
    issuer_url: String,
    client_id: String,
    client_secret: Option<SecretString>,
    redirect_uri: String,
    host_tenant: Option<Uuid>,
    login_sources: LoginSources,
    resolve_by: ResolveBy,
    http: reqwest::Client,
    // INVARIANT: refresh-only; logins rediscover, so an id_token is never checked against a stale JWKS.
    refresh_metadata: Mutex<Option<DiscoveredMetadata>>,
}

#[derive(Debug)]
struct DiscoveredMetadata {
    metadata: CoreProviderMetadata,
    discovered_at: Instant,
}

impl OidcClient {
    /// `end_session_endpoint` is not part of core discovery, so it is fetched here directly.
    #[must_use]
    pub fn flat(idp: &IdpConfig, redirect_uri: &str, http: reqwest::Client) -> Self {
        Self {
            // Do NOT normalize a trailing slash: OIDC issuer comparison is a
            // byte-exact match against the discovery `issuer` (OIDC Discovery §4.3).
            issuer_url: idp.issuer_url.clone(),
            client_id: idp.client_id.clone(),
            client_secret: idp.client_secret.clone(),
            redirect_uri: redirect_uri.to_owned(),
            host_tenant: None,
            login_sources: idp.login_sources(),
            resolve_by: idp.resolve_by,
            http,
            refresh_metadata: Mutex::default(),
        }
    }

    #[must_use]
    pub fn for_host(
        idp: &IdpConfig,
        entry: &HostIdpConfig,
        client_secret: Option<SecretString>,
        host_tenant: Uuid,
        default_redirect_uri: &str,
        http: reqwest::Client,
    ) -> Self {
        Self {
            issuer_url: entry.issuer_url.clone(),
            client_id: entry.client_id.clone(),
            client_secret: client_secret.or_else(|| idp.client_secret.clone()),
            redirect_uri: entry
                .redirect_uri
                .clone()
                .unwrap_or_else(|| default_redirect_uri.to_owned()),
            host_tenant: Some(host_tenant),
            login_sources: idp.login_sources(),
            resolve_by: idp.resolve_by,
            http,
            refresh_metadata: Mutex::default(),
        }
    }

    async fn metadata(&self) -> anyhow::Result<CoreProviderMetadata> {
        let issuer = IssuerUrl::new(self.issuer_url.clone()).context("invalid issuer_url")?;
        CoreProviderMetadata::discover_async(issuer, &self.http)
            .await
            .context("OIDC discovery")
    }

    async fn metadata_for_refresh(&self) -> anyhow::Result<CoreProviderMetadata> {
        let max_age = std::time::Duration::from_secs(REFRESH_METADATA_MAX_AGE_SECS);
        let fresh = self
            .cached_refresh_metadata()
            .as_ref()
            .filter(|cached| cached.discovered_at.elapsed() < max_age)
            .map(|cached| cached.metadata.clone());
        if let Some(metadata) = fresh {
            return Ok(metadata);
        }

        let metadata = self.metadata().await?;
        *self.cached_refresh_metadata() = Some(DiscoveredMetadata {
            metadata: metadata.clone(),
            discovered_at: Instant::now(),
        });
        Ok(metadata)
    }

    fn cached_refresh_metadata(&self) -> MutexGuard<'_, Option<DiscoveredMetadata>> {
        self.refresh_metadata
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn secret(&self) -> Option<ClientSecret> {
        self.client_secret
            .as_ref()
            .map(|secret| ClientSecret::new(secret.expose_secret().to_owned()))
    }

    pub async fn authorize(&self, scopes: &[String]) -> anyhow::Result<AuthorizeStart> {
        // Built inline (not via a helper) so the endpoint type-state markers
        // from `from_provider_metadata` + `set_redirect_uri` are preserved.
        let client = CoreClient::from_provider_metadata(
            self.metadata().await?,
            ClientId::new(self.client_id.clone()),
            self.secret(),
        )
        .set_redirect_uri(
            RedirectUrl::new(self.redirect_uri.clone()).context("invalid redirect_uri")?,
        );
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();

        let mut builder = client.authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            openidconnect::CsrfToken::new_random,
            Nonce::new_random,
        );
        // `openid` is added by the flow.
        for scope in scopes.iter().filter(|s| s.as_str() != "openid") {
            builder = builder.add_scope(Scope::new(scope.clone()));
        }
        let (url, state, nonce) = builder.set_pkce_challenge(challenge).url();

        Ok(AuthorizeStart {
            url: url.to_string(),
            state: state.secret().clone(),
            nonce: nonce.secret().clone(),
            pkce_verifier: verifier.secret().clone(),
        })
    }

    pub async fn exchange_code_pkce(
        &self,
        code: &str,
        pkce_verifier: &str,
        expected_nonce: &str,
    ) -> Result<AuthenticatedIdp, ExchangeError> {
        let login = self
            .verified_login(code, pkce_verifier, expected_nonce)
            .await
            .map_err(ExchangeError::Exchange)?;

        let raw = &login.id_token;
        if login_tenant(&payload_tenant(raw)).is_none() {
            return Err(ExchangeError::InvalidTenant { sub: login.sub });
        }
        let resolve_by = resolve_target(
            self.resolve_by,
            raw,
            &login.sub,
            &self.login_sources,
            &login.email,
        )
        .map_err(ExchangeError::UnresolvableLogin)?;

        Ok(AuthenticatedIdp {
            identity: IdpIdentity {
                tenant_id: payload_tenant(raw),
                sub: login.sub,
                email: login.email,
                resolve_by,
            },
            issuer: login.issuer,
            idp_sid: payload_string(raw, "sid"),
            id_token: login.id_token,
            refresh_token: login.refresh_token,
            expires_in: login.expires_in,
        })
    }

    async fn verified_login(
        &self,
        code: &str,
        pkce_verifier: &str,
        expected_nonce: &str,
    ) -> anyhow::Result<VerifiedLogin> {
        let client = CoreClient::from_provider_metadata(
            self.metadata().await?,
            ClientId::new(self.client_id.clone()),
            self.secret(),
        )
        .set_redirect_uri(
            RedirectUrl::new(self.redirect_uri.clone()).context("invalid redirect_uri")?,
        );
        let token = client
            .exchange_code(AuthorizationCode::new(code.to_owned()))
            .context("build code-exchange request")?
            .set_pkce_verifier(PkceCodeVerifier::new(pkce_verifier.to_owned()))
            .request_async(&self.http)
            .await
            .map_err(|e| {
                use openidconnect::RequestTokenError::ServerResponse;
                match &e {
                    ServerResponse(r) => anyhow::anyhow!(
                        "idp token endpoint rejected the code: {}{}",
                        r.error(),
                        r.error_description()
                            .map(|d| format!(" — {d}"))
                            .unwrap_or_default(),
                    ),
                    _ => anyhow::anyhow!("code exchange transport/parse error: {e}"),
                }
            })?;

        let id_token = token.id_token().context("token response has no id_token")?;
        let claims = id_token
            .claims(
                &client.id_token_verifier(),
                &Nonce::new(expected_nonce.to_owned()),
            )
            .context("id_token validation failed")?;

        Ok(VerifiedLogin {
            sub: claims.subject().to_string(),
            issuer: claims.issuer().to_string(),
            email: claims.email().map(|e| e.to_string()).unwrap_or_default(),
            id_token: id_token.to_string(),
            refresh_token: token.refresh_token().map(|r| r.secret().clone()),
            expires_in: token.expires_in().map(|d| d.as_secs()),
        })
    }

    pub async fn refresh_grant(&self, refresh_token: &str, send_by: Instant) -> RefreshOutcome {
        use openidconnect::RequestTokenError::ServerResponse;
        use openidconnect::core::CoreErrorResponseType;

        let metadata = match self.metadata_for_refresh().await {
            Ok(m) => m,
            Err(e) => return RefreshOutcome::Transient(format!("discovery: {e:#}")),
        };
        if Instant::now() > send_by {
            return RefreshOutcome::Transient(
                "token request not sent: the refresh reached it after its send-by time".to_owned(),
            );
        }
        let client = CoreClient::from_provider_metadata(
            metadata,
            ClientId::new(self.client_id.clone()),
            self.secret(),
        );
        let rt = openidconnect::RefreshToken::new(refresh_token.to_owned());
        let request = match client.exchange_refresh_token(&rt) {
            Ok(r) => r,
            Err(e) => {
                *self.cached_refresh_metadata() = None;
                return RefreshOutcome::Transient(format!("build refresh request: {e}"));
            }
        };
        let result = request.request_async(&self.http).await;

        match result {
            Ok(token) => RefreshOutcome::Refreshed {
                // Most IdPs rotate (one-time-use); keeping the old token when
                // none is returned matches RFC 6749 §6.
                new_refresh_token: token.refresh_token().map(|r| r.secret().clone()),
                expires_in: token.expires_in().map(|d| d.as_secs()),
            },
            Err(ServerResponse(r)) if *r.error() == CoreErrorResponseType::InvalidGrant => {
                RefreshOutcome::InvalidGrant(
                    r.error_description()
                        .map(ToString::to_string)
                        .unwrap_or_default(),
                )
            }
            Err(e) => {
                *self.cached_refresh_metadata() = None;
                RefreshOutcome::Transient(format!("{e}"))
            }
        }
    }

    #[must_use]
    pub fn issuer(&self) -> &str {
        &self.issuer_url
    }

    #[must_use]
    pub fn host_tenant(&self) -> Option<Uuid> {
        self.host_tenant
    }

    #[must_use]
    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub async fn idp_jwks(&self) -> anyhow::Result<jsonwebtoken::jwk::JwkSet> {
        #[derive(serde::Deserialize)]
        struct Disco {
            jwks_uri: String,
        }
        let disco: Disco = self
            .http
            .get(format!(
                "{}/.well-known/openid-configuration",
                self.issuer_url.trim_end_matches('/')
            ))
            .send()
            .await
            .context("fetch IdP discovery")?
            .json()
            .await
            .context("decode IdP discovery")?;
        self.http
            .get(&disco.jwks_uri)
            .send()
            .await
            .context("fetch IdP JWKS")?
            .json()
            .await
            .context("decode IdP JWKS")
    }

    #[must_use]
    pub async fn rp_logout_url(
        &self,
        id_token_hint: &str,
        post_logout_redirect_uri: &str,
    ) -> Option<String> {
        #[derive(serde::Deserialize)]
        struct Disco {
            end_session_endpoint: Option<String>,
        }
        let disco: Disco = self
            .http
            .get(format!(
                "{}/.well-known/openid-configuration",
                self.issuer_url.trim_end_matches('/')
            ))
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        let endpoint = disco.end_session_endpoint?;
        let mut url = url::Url::parse(&endpoint).ok()?;
        url.query_pairs_mut()
            .append_pair("id_token_hint", id_token_hint)
            .append_pair("post_logout_redirect_uri", post_logout_redirect_uri);
        Some(url.into())
    }
}

pub(crate) fn login_tenant(tenant_claim_value: &str) -> Option<Uuid> {
    Uuid::parse_str(tenant_claim_value.trim()).ok()
}

/// The broker realm stamps this claim on every id_token (ADR-0003).
const TENANT_CLAIM: &str = "tenant_id";

/// A string array is tolerated by taking its first entry (a Keycloak multivalued mapper).
fn payload_tenant(jwt: &str) -> String {
    match unverified_jwt_payload(jwt)
        .as_ref()
        .and_then(|v| v.get(TENANT_CLAIM).cloned())
    {
        Some(serde_json::Value::String(s)) => s,
        Some(v) => serde_json::from_value::<Vec<String>>(v)
            .ok()
            .and_then(|mut t| (!t.is_empty()).then(|| t.remove(0)))
            .unwrap_or_default(),
        None => String::new(),
    }
}

/// The broker realm stamps the alias of the brokered IdP of the login (ADR-0003).
const IDP_ALIAS_CLAIM: &str = "idp_alias";
/// The broker realm stamps the alias of the IdP that last wrote the upstream ID (ADR-0003).
const IDP_SUB_ALIAS_CLAIM: &str = "idp_sub_alias";

fn login_source<'a>(sources: &'a LoginSources, raw: &str) -> anyhow::Result<&'a LoginSource> {
    let tenant = login_tenant(&payload_tenant(raw)).with_context(|| {
        format!("id_token carries no UUID `{TENANT_CLAIM}` claim — refusing the login")
    })?;
    let claims = unverified_jwt_payload(raw).unwrap_or_default();
    let names_claim = |name: &str| claims.get(name).is_some_and(|v| !v.is_null());

    // SAFETY: a present alias claim of any shape is a brokered login; it never falls through to local login.
    if names_claim(IDP_ALIAS_CLAIM) {
        return brokered_source(sources, tenant, raw);
    }
    anyhow::ensure!(
        !names_claim(IDP_SUB_ALIAS_CLAIM),
        "id_token carries `{IDP_SUB_ALIAS_CLAIM}` but no `{IDP_ALIAS_CLAIM}`: the upstream ID \
         belongs to a brokered IdP — refusing the login"
    );
    sources.local_login.get(&tenant).with_context(|| {
        format!(
            "id_token names no brokered IdP and idp.local_login does not map tenant {tenant} \
             — refusing the login"
        )
    })
}

fn brokered_source<'a>(
    sources: &'a LoginSources,
    tenant: Uuid,
    raw: &str,
) -> anyhow::Result<&'a LoginSource> {
    let alias = payload_string(raw, IDP_ALIAS_CLAIM).with_context(|| {
        format!("id_token `{IDP_ALIAS_CLAIM}` claim is not a string — refusing the login")
    })?;
    let sub_alias = payload_string(raw, IDP_SUB_ALIAS_CLAIM);
    anyhow::ensure!(
        sub_alias.as_deref() == Some(alias.as_str()),
        "id_token names the brokered IdP {alias:?}, but its upstream ID came from \
         {sub_alias:?} (`{IDP_SUB_ALIAS_CLAIM}`) — refusing the login"
    );
    sources
        .brokered_idps
        .get(&tenant)
        .and_then(|by_alias| by_alias.get(&alias))
        .with_context(|| {
            format!(
                "id_token names the brokered IdP {alias:?} of tenant {tenant}, \
                 which idp.brokered_idps does not map — refusing the login"
            )
        })
}

fn resolve_target(
    mode: ResolveBy,
    raw: &str,
    sub: &str,
    sources: &LoginSources,
    email: &str,
) -> anyhow::Result<crate::identity::ResolveTarget> {
    match mode {
        ResolveBy::ExternalId => {
            let source = login_source(sources, raw)?;
            let claim = &source.external_id_claim;
            let external_id = extract_external_id(raw, claim, sub).with_context(|| {
                format!(
                    "id_token carries no non-empty `{claim}` claim \
                     (external_id_claim) — cannot resolve person for login"
                )
            })?;
            Ok(crate::identity::ResolveTarget::ExternalId {
                source_type: source.source_type.clone(),
                external_id,
            })
        }
        ResolveBy::Email => {
            let email = email.trim();
            if email.is_empty() {
                tracing::warn!(
                    sub = %sub,
                    "id_token carries no `email` claim but idp.resolve_by is email — \
                     check the IdP's claim mapping; refusing the login"
                );
                anyhow::bail!(
                    "id_token carries no non-empty `email` claim (idp.resolve_by = email) — \
                     cannot resolve person for login"
                );
            }
            // Only an explicit `false` refuses: many providers omit `email_verified`.
            if payload_bool(raw, "email_verified") == Some(false) {
                tracing::warn!(
                    sub = %sub,
                    "id_token says email_verified=false and idp.resolve_by is email — \
                     refusing the login"
                );
                anyhow::bail!(
                    "id_token carries email_verified=false (idp.resolve_by = email) — \
                     refusing to resolve a person by an unverified address"
                );
            }
            Ok(crate::identity::ResolveTarget::RosterEmail(
                email.to_owned(),
            ))
        }
    }
}

fn extract_external_id(raw_id_token: &str, external_id_claim: &str, sub: &str) -> Option<String> {
    if external_id_claim == "sub" {
        return Some(sub.to_owned());
    }
    payload_string(raw_id_token, external_id_claim).filter(|v| !v.is_empty())
}

pub(crate) fn payload_string(jwt: &str, field: &str) -> Option<String> {
    unverified_jwt_payload(jwt)?
        .get(field)?
        .as_str()
        .map(std::borrow::ToOwned::to_owned)
}

fn payload_bool(jwt: &str, field: &str) -> Option<bool> {
    unverified_jwt_payload(jwt)?.get(field)?.as_bool()
}

pub(crate) fn unverified_jwt_payload(jwt: &str) -> Option<serde_json::Value> {
    let segment = jwt.split('.').nth(1)?;
    let bytes = B64.decode(segment).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
#[path = "oidc_refresh_tests.rs"]
mod refresh_tests;

#[cfg(test)]
#[path = "oidc_brokered_login_tests.rs"]
mod brokered_login_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn jwt_with(claims: &serde_json::Value) -> String {
        let body = B64.encode(serde_json::to_vec(claims).unwrap());
        format!("e30.{body}.sig")
    }

    const TENANT_A: &str = "00000000-0000-4000-8000-00000000000a";
    const TENANT_B: &str = "00000000-0000-4000-8000-00000000000b";
    const TENANT_C: &str = "00000000-0000-4000-8000-00000000000c";

    fn source(source_type: &str, claim: &str) -> LoginSource {
        LoginSource {
            source_type: source_type.to_owned(),
            external_id_claim: claim.to_owned(),
        }
    }

    fn local_login_of_a(claim: &str) -> LoginSources {
        LoginSources {
            local_login: std::collections::HashMap::from([(
                Uuid::parse_str(TENANT_A).unwrap(),
                source("faketest", claim),
            )]),
            ..LoginSources::default()
        }
    }

    fn with_tenant_a(claims: &serde_json::Value) -> String {
        let mut claims = claims.clone();
        if claims.get("tenant_id").is_none() {
            claims["tenant_id"] = serde_json::json!(TENANT_A);
        }
        jwt_with(&claims)
    }

    fn idps(entries: &[(&str, &str, &str)]) -> std::collections::HashMap<String, LoginSource> {
        entries
            .iter()
            .map(|(alias, source_type, claim)| ((*alias).to_owned(), source(source_type, claim)))
            .collect()
    }

    /// Tenant A: two brokered IdPs and local login. Tenant B: one brokered IdP.
    /// Tenant C: local login only.
    fn three_tenants() -> LoginSources {
        LoginSources {
            brokered_idps: std::collections::HashMap::from([
                (
                    Uuid::parse_str(TENANT_A).unwrap(),
                    idps(&[
                        ("entra", "ms-entra", "idp_sub"),
                        ("github", "github", "sub"),
                    ]),
                ),
                (
                    Uuid::parse_str(TENANT_B).unwrap(),
                    idps(&[("entra", "okta", "idp_sub")]),
                ),
            ]),
            local_login: std::collections::HashMap::from([
                (
                    Uuid::parse_str(TENANT_A).unwrap(),
                    source("keycloak", "idp_sub"),
                ),
                (
                    Uuid::parse_str(TENANT_C).unwrap(),
                    source("keycloak-c", "sub"),
                ),
            ]),
        }
    }

    fn external_id_target(claims: &serde_json::Value) -> anyhow::Result<(String, String)> {
        let mut claims = claims.clone();
        if claims.get("tenant_id").is_none() {
            claims["tenant_id"] = serde_json::json!(TENANT_A);
        }
        if claims.get("idp_sub_alias").is_none() && claims.get("idp_alias").is_some() {
            claims["idp_sub_alias"] = claims["idp_alias"].clone();
        }
        if claims["tenant_id"].is_null() {
            claims.as_object_mut().unwrap().remove("tenant_id");
        }
        let jwt = jwt_with(&claims);
        let sub = claims["sub"].as_str().unwrap_or_default();
        match resolve_target(ResolveBy::ExternalId, &jwt, sub, &three_tenants(), "")? {
            crate::identity::ResolveTarget::ExternalId {
                source_type,
                external_id,
            } => Ok((source_type, external_id)),
            other => anyhow::bail!("not an external-id target: {other:?}"),
        }
    }

    #[test]
    fn each_brokered_idp_resolves_under_its_own_source_type_and_claim() {
        for (case, claims, expected) in [
            (
                "entra reads idp_sub",
                serde_json::json!({"sub": "kc-1", "idp_alias": "entra", "idp_sub": "oid-1"}),
                ("ms-entra", "oid-1"),
            ),
            (
                "github reads sub",
                serde_json::json!({"sub": "kc-1", "idp_alias": "github", "idp_sub": "oid-1"}),
                ("github", "kc-1"),
            ),
            (
                "another tenant's entra is another directory",
                serde_json::json!({"sub": "kc-1", "tenant_id": TENANT_B, "idp_alias": "entra", "idp_sub": "oid-1"}),
                ("okta", "oid-1"),
            ),
            (
                "a realm user of tenant A reads the local login of tenant A",
                serde_json::json!({"sub": "kc-1", "idp_sub": "roster-1"}),
                ("keycloak", "roster-1"),
            ),
            (
                "a realm user of tenant C reads the local login of tenant C",
                serde_json::json!({"sub": "kc-1", "tenant_id": TENANT_C, "idp_sub": "roster-1"}),
                ("keycloak-c", "kc-1"),
            ),
        ] {
            let (source_type, external_id) = external_id_target(&claims).expect(case);
            assert_eq!(
                (source_type.as_str(), external_id.as_str()),
                expected,
                "wrong source for: {case}"
            );
        }
    }

    #[test]
    fn a_login_that_names_no_mapped_brokered_idp_is_refused() {
        for (case, claims) in [
            (
                "realm user of a tenant without local login",
                serde_json::json!({"sub": "kc-1", "tenant_id": TENANT_B, "idp_sub": "oid-1"}),
            ),
            (
                "realm user of tenant A without the local claim",
                serde_json::json!({"sub": "kc-1"}),
            ),
            (
                "upstream ID of a brokered IdP without the alias claim",
                serde_json::json!({"sub": "kc-1", "idp_sub": "oid-1", "idp_sub_alias": "entra"}),
            ),
            (
                "upstream ID alias of another shape without the alias claim",
                serde_json::json!({"sub": "kc-1", "idp_sub": "oid-1", "idp_sub_alias": ["entra"]}),
            ),
            (
                "no tenant claim on a realm user",
                serde_json::json!({"sub": "kc-1", "tenant_id": null, "idp_sub": "roster-1"}),
            ),
            (
                "no tenant claim on a brokered login",
                serde_json::json!({"sub": "kc-1", "tenant_id": null, "idp_alias": "entra", "idp_sub": "oid-1"}),
            ),
            (
                "alias claim of another shape on a realm user",
                serde_json::json!({"sub": "kc-1", "idp_alias": 7, "idp_sub_alias": 7, "idp_sub": "roster-1"}),
            ),
            (
                "alias not in the map",
                serde_json::json!({"sub": "kc-1", "idp_alias": "gitlab", "idp_sub": "oid-1"}),
            ),
            (
                "alias differs in case",
                serde_json::json!({"sub": "kc-1", "idp_alias": "Entra", "idp_sub": "oid-1"}),
            ),
            (
                "alias is not a string",
                serde_json::json!({"sub": "kc-1", "idp_alias": ["entra"], "idp_sub": "oid-1"}),
            ),
            (
                "mapped alias without its claim",
                serde_json::json!({"sub": "kc-1", "idp_alias": "entra"}),
            ),
            (
                "upstream ID written by another IdP of a linked account",
                serde_json::json!({"sub": "kc-1", "idp_alias": "entra", "idp_sub": "583231", "idp_sub_alias": "github"}),
            ),
            (
                "upstream ID that names no IdP",
                serde_json::json!({"sub": "kc-1", "idp_alias": "entra", "idp_sub": "oid-1", "idp_sub_alias": null}),
            ),
            (
                "alias mapped only in another tenant",
                serde_json::json!({"sub": "kc-1", "tenant_id": TENANT_B, "idp_alias": "github", "idp_sub": "oid-1"}),
            ),
            (
                "tenant the map does not name",
                serde_json::json!({"sub": "kc-1", "tenant_id": "00000000-0000-4000-8000-00000000000c", "idp_alias": "entra", "idp_sub": "oid-1"}),
            ),
            (
                "tenant claim is not a UUID",
                serde_json::json!({"sub": "kc-1", "tenant_id": "tenant-a", "idp_alias": "entra", "idp_sub": "oid-1"}),
            ),
        ] {
            assert!(
                external_id_target(&claims).is_err(),
                "should refuse: {case}"
            );
        }
    }

    #[test]
    fn a_local_login_never_answers_a_token_that_names_a_brokered_idp() {
        let jwt = with_tenant_a(
            &serde_json::json!({"sub": "kc-1", "idp_alias": "anything", "idp_sub_alias": "anything"}),
        );
        assert!(
            resolve_target(
                ResolveBy::ExternalId,
                &jwt,
                "kc-1",
                &local_login_of_a("sub"),
                ""
            )
            .is_err()
        );
    }

    #[test]
    fn tenant_claim_string_and_array_shapes() {
        let jwt = jwt_with(&serde_json::json!({"tenant_id": "t1"}));
        assert_eq!(payload_tenant(&jwt), "t1");

        let jwt = jwt_with(&serde_json::json!({"tenant_id": ["t1", "t2"]}));
        assert_eq!(payload_tenant(&jwt), "t1");
    }

    #[test]
    fn tenant_claim_absent_or_malformed_is_empty() {
        let jwt = jwt_with(&serde_json::json!({"sub": "u1"}));
        assert!(payload_tenant(&jwt).is_empty());

        let jwt = jwt_with(&serde_json::json!({"tenant_id": 42}));
        assert!(payload_tenant(&jwt).is_empty());
        let jwt = jwt_with(&serde_json::json!({"tenant_id": ["t1", 2]}));
        assert!(payload_tenant(&jwt).is_empty());
    }

    #[test]
    fn an_id_token_without_a_uuid_tenant_claim_is_denied_login() {
        for (case, claims) in [
            ("no tenant claim", serde_json::json!({"sub": "u1"})),
            (
                "empty claim",
                serde_json::json!({"sub": "u1", "tenant_id": ""}),
            ),
            (
                "blank claim",
                serde_json::json!({"sub": "u1", "tenant_id": "  "}),
            ),
            (
                "not a UUID",
                serde_json::json!({"sub": "u1", "tenant_id": "tenant-a"}),
            ),
            (
                "not a string",
                serde_json::json!({"sub": "u1", "tenant_id": 42}),
            ),
            (
                "claim under another name",
                serde_json::json!({"sub": "u1", "tid": "00000000-0000-4000-8000-000000000001"}),
            ),
        ] {
            let jwt = jwt_with(&claims);
            assert_eq!(
                login_tenant(&payload_tenant(&jwt)),
                None,
                "should deny login: {case}"
            );
        }
    }

    #[test]
    fn each_login_gets_the_tenant_of_its_own_id_token() {
        let tenant_a = Uuid::from_u128(0xa);
        let tenant_b = Uuid::from_u128(0xb);
        for (case, claim, expected) in [
            (
                "tenant A",
                serde_json::json!(tenant_a.to_string()),
                tenant_a,
            ),
            (
                "tenant B",
                serde_json::json!(tenant_b.to_string()),
                tenant_b,
            ),
            (
                "upper case",
                serde_json::json!(tenant_b.to_string().to_uppercase()),
                tenant_b,
            ),
            (
                "multivalued mapper",
                serde_json::json!([tenant_a.to_string(), tenant_b.to_string()]),
                tenant_a,
            ),
        ] {
            let jwt = jwt_with(&serde_json::json!({"sub": "u1", "tenant_id": claim}));
            assert_eq!(
                login_tenant(&payload_tenant(&jwt)),
                Some(expected),
                "wrong tenant for: {case}"
            );
        }
    }

    #[test]
    fn external_id_uses_configured_claim_when_present() {
        let jwt = jwt_with(&serde_json::json!({"sub": "pairwise-sub", "oid": "entra-oid-123"}));
        assert_eq!(
            extract_external_id(&jwt, "oid", "pairwise-sub").as_deref(),
            Some("entra-oid-123")
        );
    }

    #[test]
    fn external_id_claim_absent_fails_closed() {
        let jwt = jwt_with(&serde_json::json!({"sub": "pairwise-sub"}));
        assert_eq!(extract_external_id(&jwt, "oid", "pairwise-sub"), None);
    }

    #[test]
    fn external_id_claim_present_but_empty_fails_closed() {
        let jwt = jwt_with(&serde_json::json!({"sub": "pairwise-sub", "oid": ""}));
        assert_eq!(extract_external_id(&jwt, "oid", "pairwise-sub"), None);
    }

    #[test]
    fn external_id_defaults_to_sub() {
        let jwt = jwt_with(&serde_json::json!({"sub": "idp|dev-lead"}));
        assert_eq!(
            extract_external_id(&jwt, "sub", "idp|dev-lead").as_deref(),
            Some("idp|dev-lead")
        );
    }

    #[test]
    fn external_id_mode_is_unchanged_and_still_fails_closed() {
        let with_oid = with_tenant_a(&serde_json::json!({"sub": "pairwise", "oid": "dir-id"}));
        assert!(matches!(
            resolve_target(ResolveBy::ExternalId, &with_oid, "pairwise", &local_login_of_a("oid"), "user@example.com")
                .expect("resolves"),
            crate::identity::ResolveTarget::ExternalId { ref external_id, .. } if external_id == "dir-id"
        ));

        let without_oid = with_tenant_a(&serde_json::json!({"sub": "pairwise"}));
        assert!(
            resolve_target(
                ResolveBy::ExternalId,
                &without_oid,
                "pairwise",
                &local_login_of_a("oid"),
                "user@example.com"
            )
            .is_err(),
            "a missing external id must refuse, not fall through to the address",
        );
    }

    #[test]
    fn email_mode_resolves_against_the_roster_and_refuses_without_an_address() {
        let jwt = jwt_with(&serde_json::json!({"sub": "kc-uuid", "email": "user@example.com"}));
        assert!(matches!(
            resolve_target(ResolveBy::Email, &jwt, "kc-uuid", &LoginSources::default(), "user@example.com")
                .expect("resolves"),
            crate::identity::ResolveTarget::RosterEmail(ref v) if v == "user@example.com"
        ));

        for absent in ["", "   "] {
            assert!(
                resolve_target(
                    ResolveBy::Email,
                    &jwt,
                    "kc-uuid",
                    &LoginSources::default(),
                    absent
                )
                .is_err(),
                "an empty address must refuse the login",
            );
        }
    }

    #[test]
    fn an_unverified_address_is_refused_only_when_the_idp_says_so() {
        let unverified = jwt_with(
            &serde_json::json!({"sub": "s", "email": "user@example.com", "email_verified": false}),
        );
        assert!(
            resolve_target(
                ResolveBy::Email,
                &unverified,
                "s",
                &LoginSources::default(),
                "user@example.com"
            )
            .is_err(),
            "email_verified=false must refuse",
        );

        for tolerated in [
            serde_json::json!({"sub": "s", "email": "user@example.com", "email_verified": true}),
            serde_json::json!({"sub": "s", "email": "user@example.com"}),
        ] {
            let jwt = jwt_with(&tolerated);
            assert!(
                resolve_target(
                    ResolveBy::Email,
                    &jwt,
                    "s",
                    &LoginSources::default(),
                    "user@example.com"
                )
                .is_ok(),
                "{tolerated} must resolve",
            );
        }
    }

    #[test]
    fn override_email_target_never_reads_external_id_claim() {
        let login = crate::identity::IdpIdentity {
            sub: "idp|dev-lead".to_owned(),
            email: "dev@company.nonpresent".to_owned(),
            tenant_id: "t1".to_owned(),
            resolve_by: crate::identity::ResolveTarget::ExternalId {
                source_type: "faketest".to_owned(),
                external_id: "idp|dev-lead".to_owned(),
            },
        };
        let override_target = crate::identity::IdpIdentity {
            sub: String::new(),
            email: "bob@example.com".to_owned(),
            tenant_id: "t1".to_owned(),
            resolve_by: crate::identity::ResolveTarget::Email("bob@example.com".to_owned()),
        };
        assert!(matches!(
            login.resolve_by,
            crate::identity::ResolveTarget::ExternalId { ref external_id, .. } if external_id == "idp|dev-lead"
        ));
        assert!(matches!(
            override_target.resolve_by,
            crate::identity::ResolveTarget::Email(ref v) if v == "bob@example.com"
        ));
    }
}
