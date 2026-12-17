use std::collections::HashMap;

use secrecy::{ExposeSecret as _, SecretString};
use serde::Deserialize;
use toolkit::bootstrap::AppConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoRefreshTokenPolicy {
    Strict,
    LoginOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolveBy {
    ExternalId,
    Email,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct HostIdpConfig {
    pub issuer_url: String,
    pub client_id: String,
    #[serde(deserialize_with = "empty_as_none")]
    pub client_secret: Option<SecretString>,
    #[serde(deserialize_with = "empty_as_none")]
    pub client_secret_env: Option<String>,
    #[serde(deserialize_with = "empty_as_none")]
    pub redirect_uri: Option<String>,
    pub tenant_id: Option<uuid::Uuid>,
    /// The tenant is suspended (#4390): no sign-in and no token of it is accepted.
    pub suspended: bool,
    #[serde(deserialize_with = "empty_as_none")]
    pub display_name: Option<String>,
    pub settings: Option<crate::tenant_settings::TenantFrontendSettings>,
    // WORKAROUND: config Secrets of older installs still set this key; accepted and ignored.
    #[serde(rename = "default_tenant_id")]
    pub retired_default_tenant_id: Option<serde::de::IgnoredAny>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginSource {
    pub source_type: String,
    pub external_id_claim: String,
}

pub type BrokeredIdps = HashMap<uuid::Uuid, HashMap<String, LoginSource>>;

pub type LocalLogin = HashMap<uuid::Uuid, LoginSource>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoginSources {
    pub brokered_idps: BrokeredIdps,
    pub local_login: LocalLogin,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IdpConfig {
    pub issuer_url: String,
    pub client_id: String,
    #[serde(deserialize_with = "empty_as_none")]
    pub client_secret: Option<SecretString>,
    // WORKAROUND: config Secrets of older installs still set this key; accepted and ignored.
    #[serde(rename = "tenant_claim")]
    pub retired_tenant_claim: Option<serde::de::IgnoredAny>,
    // WORKAROUND: config Secrets of older installs still set these keys; accepted and ignored.
    #[serde(rename = "source_type")]
    pub retired_source_type: Option<serde::de::IgnoredAny>,
    #[serde(rename = "external_id_claim")]
    pub retired_external_id_claim: Option<serde::de::IgnoredAny>,
    #[serde(deserialize_with = "de_json_map")]
    pub brokered_idps: BrokeredIdps,
    #[serde(deserialize_with = "de_json_map")]
    pub local_login: LocalLogin,
    pub resolve_by: ResolveBy,
    pub provision_on_login: bool,
    // WORKAROUND: config Secrets of older installs still set this key; accepted and ignored.
    #[serde(rename = "default_tenant_id")]
    pub retired_default_tenant_id: Option<serde::de::IgnoredAny>,
    #[serde(deserialize_with = "empty_as_none")]
    pub extra_ca_cert_path: Option<String>,
    #[serde(deserialize_with = "de_json_map")]
    pub hosts: HashMap<String, HostIdpConfig>,
    pub refresh_enabled: bool,
    pub refresh_safety_margin_seconds: u64,
    pub refresh_concurrency: u32,
    pub no_refresh_token_policy: NoRefreshTokenPolicy,
    pub refresher_tick_seconds: u64,
    pub refresh_due_jitter_seconds: u64,
}

impl Default for IdpConfig {
    fn default() -> Self {
        Self {
            issuer_url: String::new(),
            client_id: String::new(),
            client_secret: None,
            retired_tenant_claim: None,
            retired_source_type: None,
            retired_external_id_claim: None,
            brokered_idps: HashMap::new(),
            local_login: HashMap::new(),
            resolve_by: ResolveBy::ExternalId,
            provision_on_login: false,
            retired_default_tenant_id: None,
            extra_ca_cert_path: None,
            hosts: HashMap::new(),
            refresh_enabled: true,
            refresh_safety_margin_seconds: 60,
            refresh_concurrency: 128,
            no_refresh_token_policy: NoRefreshTokenPolicy::Strict,
            refresher_tick_seconds: 5,
            refresh_due_jitter_seconds: 30,
        }
    }
}

impl IdpConfig {
    #[must_use]
    pub fn login_sources(&self) -> LoginSources {
        LoginSources {
            brokered_idps: self.brokered_idps.clone(),
            local_login: self.local_login.clone(),
        }
    }

    /// Tenants of hosts with `suspended: true`.
    pub fn suspended_tenants(&self) -> Vec<uuid::Uuid> {
        let mut tenants: Vec<uuid::Uuid> = self
            .hosts
            .values()
            .filter(|host| host.suspended)
            .filter_map(|host| host.tenant_id)
            .collect();
        tenants.sort_unstable();
        tenants.dedup();
        tenants
    }

    pub fn is_suspended(&self, tenant: uuid::Uuid) -> bool {
        self.hosts
            .values()
            .any(|host| host.suspended && host.tenant_id == Some(tenant))
    }

    /// A session or grant whose stored tenant is not a UUID is not refused here;
    /// the other checks refuse it.
    pub fn is_suspended_str(&self, tenant: &str) -> bool {
        uuid::Uuid::parse_str(tenant).is_ok_and(|tenant| self.is_suspended(tenant))
    }

    /// Retired keys this config still sets; the authenticator ignores their values.
    pub(crate) fn retired_keys(&self) -> Vec<&'static str> {
        let host_sets_default_tenant_id = self
            .hosts
            .values()
            .any(|host| host.retired_default_tenant_id.is_some());

        let mut keys = Vec::new();
        if self.retired_default_tenant_id.is_some() || host_sets_default_tenant_id {
            keys.push("default_tenant_id");
        }
        if self.retired_tenant_claim.is_some() {
            keys.push("tenant_claim");
        }
        if self.retired_source_type.is_some() {
            keys.push("source_type");
        }
        if self.retired_external_id_claim.is_some() {
            keys.push("external_id_claim");
        }
        keys
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ServiceRegistryEntry {
    pub public_keys: Vec<String>,
    pub public_key_paths: Vec<String>,
    pub roles: Vec<String>,
    #[serde(deserialize_with = "de_list")]
    pub tenants: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServiceTokensConfig {
    pub token_bind_addr: String,
    pub audience: String,
    pub assertion_max_lifetime_seconds: u64,
    pub token_ttl_seconds: u64,
    pub clock_skew_leeway_seconds: u64,
    pub public_key_dir: String,
    pub services: HashMap<String, ServiceRegistryEntry>,
}

impl Default for ServiceTokensConfig {
    fn default() -> Self {
        Self {
            token_bind_addr: "0.0.0.0:8093".to_owned(),
            audience: String::new(),
            assertion_max_lifetime_seconds: 60,
            token_ttl_seconds: 300,
            clock_skew_leeway_seconds: 30,
            public_key_dir: String::new(),
            services: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RateLimitConfig {
    pub login_state_max: u64,
    pub refresh_burst: u32,
    pub refresh_per_minute: u32,
    pub callback_burst: u32,
    pub callback_per_minute: u32,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            login_state_max: 1000,
            refresh_burst: 5,
            refresh_per_minute: 6,
            callback_burst: 5,
            callback_per_minute: 10,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpOAuthConfig {
    pub enabled: bool,
    pub public_url: String,
    pub allow_insecure_private_network: bool,
    pub authorization_code_ttl_seconds: u64,
    pub access_token_ttl_seconds: u64,
}

impl Default for McpOAuthConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            public_url: String::new(),
            allow_insecure_private_network: false,
            authorization_code_ttl_seconds: 300,
            access_token_ttl_seconds: 600,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuthenticatorConfig {
    pub session_ttl_seconds: u64,
    pub session_absolute_lifetime_seconds: u64,
    pub session_refresh_safety_margin_seconds: u64,
    pub refresh_jitter_seconds: u64,
    pub refresh_grace_ms: u64,

    pub jwt_ttl_seconds: u64,
    pub jwt_reissue_after_seconds: u64,
    pub default_roles: Vec<String>,
    pub authz_cache_max_age_seconds: u64,
    pub gateway_issuer: String,
    pub jwt_audience: String,
    pub api_token_lookup_slots: usize,

    pub redirect_uri: String,
    #[serde(deserialize_with = "de_list")]
    pub oidc_scopes: Vec<String>,
    pub default_return_to: SiteRelativePath,
    pub return_to_prefix: String,

    #[serde(deserialize_with = "de_list")]
    pub csrf_origins: Vec<String>,
    pub janitor_interval_seconds: u64,
    pub rate_limit: RateLimitConfig,
    pub audit: insight_audit::AuditConfig,
    pub backchannel_clock_skew_seconds: u64,
    pub backchannel_token_max_age_seconds: u64,
    pub admin_revoke_roles: Vec<String>,
    #[serde(rename = "override_enabled")]
    pub dev_impersonation_enabled: bool,
    pub token_login_enabled: bool,

    pub redis_url: String,
    pub signing_keys_path: String,
    pub identity_url: String,
    pub database_url: SecretString,

    pub bind_addr: String,

    pub idp: IdpConfig,

    pub service_tokens: ServiceTokensConfig,

    pub mcp_oauth: McpOAuthConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "String")]
pub struct SiteRelativePath(String);

impl SiteRelativePath {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SiteRelativePath {
    type Error = &'static str;

    fn try_from(path: String) -> Result<Self, Self::Error> {
        let site_relative = path.starts_with('/')
            && !path.starts_with("//")
            && !path.contains('#')
            && !path.chars().any(char::is_control);
        if site_relative {
            Ok(Self(path))
        } else {
            Err("default_return_to must be a site-relative path without a fragment")
        }
    }
}

fn de_list<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum ListOrStr {
        List(Vec<String>),
        Str(String),
    }
    Ok(match ListOrStr::deserialize(d)? {
        ListOrStr::List(v) => v,
        ListOrStr::Str(s) => s
            .split([' ', ','])
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .collect(),
    })
}

fn empty_as_none<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: From<String>,
{
    let raw = String::deserialize(d)?;
    Ok((!raw.is_empty()).then(|| T::from(raw)))
}

fn de_json_map<'de, D, K, T>(d: D) -> Result<HashMap<K, T>, D::Error>
where
    D: serde::Deserializer<'de>,
    K: serde::de::DeserializeOwned + Eq + std::hash::Hash,
    T: serde::de::DeserializeOwned,
{
    #[derive(Deserialize)]
    #[serde(
        untagged,
        bound = "K: serde::de::DeserializeOwned + Eq + std::hash::Hash, T: serde::de::DeserializeOwned"
    )]
    enum MapOrStr<K, T> {
        Map(HashMap<K, T>),
        Str(String),
    }
    match MapOrStr::<K, T>::deserialize(d)? {
        MapOrStr::Map(m) => Ok(m),
        MapOrStr::Str(s) if s.trim().is_empty() => Ok(HashMap::new()),
        MapOrStr::Str(s) => serde_json::from_str(&s)
            .map_err(|e| serde::de::Error::custom(format!("JSON object string: {e}"))),
    }
}

impl Default for AuthenticatorConfig {
    fn default() -> Self {
        Self {
            session_ttl_seconds: 600,
            session_absolute_lifetime_seconds: 28800,
            session_refresh_safety_margin_seconds: 90,
            refresh_jitter_seconds: 120,
            refresh_grace_ms: 250,
            jwt_ttl_seconds: 300,
            jwt_reissue_after_seconds: 240,
            default_roles: vec!["user".to_owned()],
            authz_cache_max_age_seconds: 30,
            gateway_issuer: String::new(),
            jwt_audience: "internal-services".to_owned(),
            api_token_lookup_slots: 8,
            redirect_uri: String::new(),
            // offline_access omitted: survives-logout token, wrong for a BFF.
            oidc_scopes: vec![
                "openid".to_owned(),
                "email".to_owned(),
                "profile".to_owned(),
            ],
            default_return_to: SiteRelativePath("/".to_owned()),
            return_to_prefix: String::new(),
            csrf_origins: Vec::new(),
            janitor_interval_seconds: 30,
            rate_limit: RateLimitConfig::default(),
            audit: insight_audit::AuditConfig::default(),
            backchannel_clock_skew_seconds: 60,
            backchannel_token_max_age_seconds: 300,
            admin_revoke_roles: vec!["session_admin".to_owned()],
            dev_impersonation_enabled: false,
            token_login_enabled: false,
            redis_url: String::new(),
            signing_keys_path: String::new(),
            identity_url: String::new(),
            database_url: SecretString::default(),
            bind_addr: "0.0.0.0:8083".to_owned(),
            idp: IdpConfig::default(),
            service_tokens: ServiceTokensConfig::default(),
            mcp_oauth: McpOAuthConfig::default(),
        }
    }
}

impl AuthenticatorConfig {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.jwt_reissue_after_seconds < self.jwt_ttl_seconds,
            "jwt_reissue_after_seconds ({}) must be < jwt_ttl_seconds ({})",
            self.jwt_reissue_after_seconds,
            self.jwt_ttl_seconds
        );
        anyhow::ensure!(
            self.session_ttl_seconds <= self.session_absolute_lifetime_seconds,
            "session_ttl_seconds must be <= session_absolute_lifetime_seconds"
        );

        validate_required_fields(self)?;
        validate_api_tokens(self)?;

        anyhow::ensure!(
            !(self.idp.resolve_by == ResolveBy::Email && self.idp.provision_on_login),
            "idp.provision_on_login cannot be used with idp.resolve_by=email — minting needs \
             the source-native id the roster observed, so no login provisions in this mode"
        );

        validate_login_sources(&self.idp)?;

        if self.idp.hosts.is_empty() {
            for (name, value) in [
                ("idp.issuer_url", &self.idp.issuer_url),
                ("idp.client_id", &self.idp.client_id),
                ("redirect_uri", &self.redirect_uri),
            ] {
                anyhow::ensure!(!value.trim().is_empty(), "{name} is required (empty)");
            }
        }
        for (host, entry) in &self.idp.hosts {
            anyhow::ensure!(
                !host.trim().is_empty()
                    && !host.contains('/')
                    && !host.contains(':')
                    && !host.chars().any(char::is_whitespace),
                "idp.hosts key {host:?} must be a bare hostname (no scheme, port, or path)"
            );
            for (name, value) in [
                ("issuer_url", &entry.issuer_url),
                ("client_id", &entry.client_id),
            ] {
                anyhow::ensure!(
                    !value.trim().is_empty(),
                    "idp.hosts.{host}.{name} is required (empty)"
                );
            }
            anyhow::ensure!(
                entry.redirect_uri.is_some() || !self.redirect_uri.trim().is_empty(),
                "idp.hosts.{host}.redirect_uri is required when redirect_uri is empty"
            );
            anyhow::ensure!(
                entry.tenant_id.is_some(),
                "idp.hosts.{host}.tenant_id is required: the tenant UUID whose users sign in on this host"
            );
            anyhow::ensure!(
                entry.client_secret.is_none() || entry.client_secret_env.is_none(),
                "idp.hosts.{host}: set client_secret or client_secret_env, not both"
            );
        }

        let prefix = &self.return_to_prefix;
        anyhow::ensure!(
            prefix.is_empty()
                || (prefix.starts_with('/') && !prefix.starts_with("//") && prefix.ends_with('/')),
            "return_to_prefix {prefix:?} must be a site-relative path prefix ending in '/'"
        );

        validate_service_tokens(&self.service_tokens, &self.bind_addr)?;
        validate_mcp_oauth(&self.mcp_oauth)?;
        self.api_tokens_database_url()?;
        Ok(())
    }

    pub fn api_tokens_database_url(&self) -> anyhow::Result<&SecretString> {
        let raw = self.database_url.expose_secret();
        anyhow::ensure!(
            !raw.trim().is_empty(),
            "database_url is required: the authenticator stores personal API tokens in MariaDB"
        );

        let url = url::Url::parse(raw)
            .map_err(|_| anyhow::anyhow!("database_url must be a MySQL URL"))?;
        anyhow::ensure!(
            url.scheme() == "mysql"
                && url.host_str().is_some()
                && !url.path().trim_matches('/').is_empty(),
            "database_url must select a MySQL database"
        );
        Ok(&self.database_url)
    }
}

fn validate_service_tokens(st: &ServiceTokensConfig, bind_addr: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !st.token_bind_addr.trim().is_empty(),
        "service_tokens.token_bind_addr is required (empty)"
    );
    anyhow::ensure!(
        st.token_bind_addr != bind_addr,
        "service_tokens.token_bind_addr ({}) must differ from bind_addr",
        st.token_bind_addr
    );
    if !st.services.is_empty() {
        anyhow::ensure!(
            !st.audience.trim().is_empty(),
            "service_tokens.audience is required when services are registered"
        );
        anyhow::ensure!(
            st.assertion_max_lifetime_seconds > 0,
            "service_tokens.assertion_max_lifetime_seconds must be > 0"
        );
        for (name, entry) in &st.services {
            anyhow::ensure!(
                !entry.public_keys.is_empty() || !entry.public_key_paths.is_empty(),
                "service_tokens.services.{name} has no public_keys or public_key_paths"
            );
            anyhow::ensure!(
                !entry.tenants.is_empty(),
                "service_tokens.services.{name}.tenants is required (empty)"
            );
            for tenant in &entry.tenants {
                anyhow::ensure!(
                    uuid::Uuid::parse_str(tenant).is_ok(),
                    "service_tokens.services.{name}.tenants entry {tenant:?} is not a UUID"
                );
            }
        }
    }
    Ok(())
}

fn validate_login_sources(idp: &IdpConfig) -> anyhow::Result<()> {
    if idp.resolve_by == ResolveBy::Email {
        for (name, is_empty) in [
            ("idp.brokered_idps", idp.brokered_idps.is_empty()),
            ("idp.local_login", idp.local_login.is_empty()),
        ] {
            anyhow::ensure!(
                is_empty,
                "{name} cannot be used with idp.resolve_by=email: an email login reads no source type"
            );
        }
        return Ok(());
    }

    anyhow::ensure!(
        !idp.brokered_idps.is_empty() || !idp.local_login.is_empty(),
        "idp.resolve_by=external_id needs a source per tenant: set idp.brokered_idps \
         (identity providers) or idp.local_login (realm users)"
    );
    for (tenant, by_alias) in &idp.brokered_idps {
        validate_tenant_idps(tenant, by_alias)?;
    }
    for (tenant, source) in &idp.local_login {
        validate_source(&format!("idp.local_login.{tenant}"), source)?;
    }
    Ok(())
}

fn validate_source(path: &str, source: &LoginSource) -> anyhow::Result<()> {
    for (name, value) in [
        ("source_type", &source.source_type),
        ("external_id_claim", &source.external_id_claim),
    ] {
        anyhow::ensure!(
            !value.trim().is_empty(),
            "{path}.{name} is required (empty)"
        );
    }
    Ok(())
}

fn validate_tenant_idps(
    tenant: &uuid::Uuid,
    by_alias: &HashMap<String, LoginSource>,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        !by_alias.is_empty(),
        "idp.brokered_idps.{tenant} maps no brokered IdP"
    );
    for (alias, source) in by_alias {
        anyhow::ensure!(
            !alias.trim().is_empty(),
            "idp.brokered_idps.{tenant} has an empty alias"
        );
        validate_source(&format!("idp.brokered_idps.{tenant}.{alias}"), source)?;
    }
    Ok(())
}

fn validate_required_fields(config: &AuthenticatorConfig) -> anyhow::Result<()> {
    for (name, value) in [
        ("gateway_issuer", &config.gateway_issuer),
        ("signing_keys_path", &config.signing_keys_path),
        ("identity_url", &config.identity_url),
    ] {
        anyhow::ensure!(!value.trim().is_empty(), "{name} is required (empty)");
    }
    Ok(())
}

fn validate_api_tokens(config: &AuthenticatorConfig) -> anyhow::Result<()> {
    anyhow::ensure!(
        config.api_token_lookup_slots > 0,
        "api_token_lookup_slots must be > 0"
    );
    Ok(())
}

fn validate_mcp_oauth(config: &McpOAuthConfig) -> anyhow::Result<()> {
    if !config.enabled {
        return Ok(());
    }

    let public_url = url::Url::parse(&config.public_url)
        .map_err(|error| anyhow::anyhow!("mcp_oauth.public_url is invalid: {error}"))?;
    let private_http = public_url.scheme() == "http"
        && config.allow_insecure_private_network
        && public_url
            .host_str()
            .and_then(|host| host.parse::<std::net::IpAddr>().ok())
            .is_some_and(|address| match address {
                std::net::IpAddr::V4(address) => address.is_private(),
                std::net::IpAddr::V6(address) => (address.segments()[0] & 0xfe00) == 0xfc00,
            });
    anyhow::ensure!(
        matches!(public_url.scheme(), "https" | "http")
            && (public_url.scheme() == "https"
                || matches!(
                    public_url.host_str(),
                    Some("localhost" | "127.0.0.1" | "::1")
                )
                || private_http)
            && public_url.path() == "/"
            && public_url.query().is_none()
            && public_url.fragment().is_none()
            && public_url.username().is_empty()
            && public_url.password().is_none(),
        "mcp_oauth.public_url must be an HTTPS origin or an allowed local HTTP origin"
    );
    anyhow::ensure!(
        config.authorization_code_ttl_seconds > 0,
        "mcp_oauth.authorization_code_ttl_seconds must be > 0"
    );
    anyhow::ensure!(
        config.access_token_ttl_seconds > 0,
        "mcp_oauth.access_token_ttl_seconds must be > 0"
    );
    Ok(())
}

pub fn extract_gear_config(app: &AppConfig) -> anyhow::Result<AuthenticatorConfig> {
    let raw = app
        .gears
        .get("authenticator")
        .and_then(|gear| gear.get("config"))
        .ok_or_else(|| {
            anyhow::anyhow!("missing `gears.authenticator.config` section in configuration")
        })?;
    serde_json::from_value(raw.clone())
        .map_err(|_| anyhow::anyhow!("invalid `gears.authenticator.config` configuration"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Host {
        gears: Gears,
    }
    #[derive(serde::Deserialize)]
    struct Gears {
        authenticator: GearSection,
    }
    #[derive(serde::Deserialize)]
    struct GearSection {
        config: AuthenticatorConfig,
    }

    fn valid_config() -> AuthenticatorConfig {
        AuthenticatorConfig {
            gateway_issuer: "https://gw.example".to_owned(),
            redirect_uri: "https://gw.example/auth/callback".to_owned(),
            signing_keys_path: "/keys".to_owned(),
            identity_url: "https://identity.example".to_owned(),
            idp: IdpConfig {
                issuer_url: "https://idp.example".to_owned(),
                client_id: "client".to_owned(),
                local_login: HashMap::from([(TENANT, source("keycloak", "sub"))]),
                ..IdpConfig::default()
            },
            database_url: SecretString::from("mysql://u:p@mariadb:3306/authenticator"),
            ..AuthenticatorConfig::default()
        }
    }

    #[test]
    fn printed_config_hides_every_secret_field() -> anyhow::Result<()> {
        use secrecy::ExposeSecret;

        let host = serde_json::json!({
            "tenant-a.example": {
                "issuer_url": "https://idp-a.example",
                "client_id": "client-a",
                "client_secret": "sentinel-host-client-secret"
            }
        });
        for hosts in [host.clone(), serde_json::Value::String(host.to_string())] {
            let gear = serde_json::json!({
                "redis_url": "redis://:sentinel-redis-url@redis:6379",
                "idp": { "client_secret": "sentinel-client-secret", "hosts": hosts },
            });
            let typed: AuthenticatorConfig = serde_json::from_value(gear.clone())?;
            let secret_fields = [
                typed.redis_url.as_str(),
                typed
                    .idp
                    .client_secret
                    .as_ref()
                    .map_or("", ExposeSecret::expose_secret),
                typed.idp.hosts["tenant-a.example"]
                    .client_secret
                    .as_ref()
                    .map_or("", ExposeSecret::expose_secret),
            ];
            assert!(
                secret_fields.iter().all(|field| field.contains("sentinel")),
                "the fixture should fill every secret field: {secret_fields:?}"
            );

            let mut config = toolkit::bootstrap::AppConfig::default();
            config.gears.insert(
                "authenticator".to_owned(),
                serde_json::json!({ "config": gear }),
            );
            let printed = insight_print_config::redacted_yaml(&config)?;

            assert!(
                !printed.contains("sentinel"),
                "a secret printed in clear with hosts {hosts}:\n{printed}"
            );
        }
        Ok(())
    }

    #[test]
    fn return_to_prefix_must_be_site_relative_and_boundaried() {
        for ok in ["", "/app/"] {
            let cfg = AuthenticatorConfig {
                return_to_prefix: ok.to_owned(),
                ..valid_config()
            };
            assert!(cfg.validate().is_ok(), "should accept prefix {ok:?}");
        }

        for bad in ["/app", "app/", "//evil/", "https://evil/"] {
            let cfg = AuthenticatorConfig {
                return_to_prefix: bad.to_owned(),
                ..valid_config()
            };
            assert!(cfg.validate().is_err(), "should reject prefix {bad:?}");
        }
    }

    #[test]
    fn the_lookup_slots_have_a_default_and_must_be_usable() {
        assert_eq!(AuthenticatorConfig::default().api_token_lookup_slots, 8);

        let cfg = AuthenticatorConfig {
            api_token_lookup_slots: 0,
            ..valid_config()
        };
        assert!(cfg.validate().is_err(), "should reject zero slots");
    }

    #[test]
    fn database_url_is_a_mysql_url_naming_a_database() {
        let cfg = AuthenticatorConfig {
            database_url: SecretString::from("mysql://u:p@mariadb:3306/authenticator"),
            ..valid_config()
        };
        assert!(cfg.validate().is_ok(), "should accept a MySQL URL");

        for bad in [
            "",
            "  ",
            "postgres://u:p@db/authenticator",
            "mysql://u:p@mariadb:3306",
            "mysql://u:p@mariadb:3306/",
            "not a url",
        ] {
            let cfg = AuthenticatorConfig {
                database_url: SecretString::from(bad),
                ..valid_config()
            };
            assert!(cfg.validate().is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn print_config_redacts_the_database_url() -> anyhow::Result<()> {
        let mut app = AppConfig::default();
        app.gears.insert(
            "authenticator".to_owned(),
            serde_json::json!({"config": {"database_url": "mysql://u:hunter2@mariadb/authenticator"}}),
        );

        let yaml = insight_print_config::redacted_yaml(&app)?;

        assert!(!yaml.contains("hunter2"));
        Ok(())
    }

    #[test]
    fn the_config_debug_output_hides_the_database_url() {
        let cfg = AuthenticatorConfig {
            database_url: SecretString::from("mysql://u:hunter2@mariadb/authenticator"),
            ..valid_config()
        };

        assert!(!format!("{cfg:?}").contains("hunter2"));
    }

    #[test]
    fn a_config_secret_from_an_older_release_with_default_tenant_id_still_parses() {
        for value in ["\"\"", "\"00000000-0000-4000-8000-000000000001\""] {
            let idp: IdpConfig = serde_yaml::from_str(&format!("default_tenant_id: {value}"))
                .expect("the retired key parses");
            assert!(
                idp.retired_default_tenant_id.is_some(),
                "should mark the key: {value}"
            );
        }
    }

    #[test]
    fn a_config_secret_from_an_older_release_with_tenant_claim_still_parses() {
        for value in ["tenant_id", "tid"] {
            let idp: IdpConfig = serde_yaml::from_str(&format!("tenant_claim: {value}"))
                .expect("the retired key parses");
            assert!(
                idp.retired_tenant_claim.is_some(),
                "should mark the key: {value}"
            );
        }
    }

    #[test]
    fn each_retired_key_a_config_still_sets_is_reported() {
        for (yaml, expected) in [
            ("local_login: \"\"", vec![]),
            ("default_tenant_id: \"\"", vec!["default_tenant_id"]),
            (
                "hosts:\n  a.example:\n    default_tenant_id: \"\"",
                vec!["default_tenant_id"],
            ),
            ("tenant_claim: tid", vec!["tenant_claim"]),
            (
                "tenant_claim: tenant_id\ndefault_tenant_id: \"\"",
                vec!["default_tenant_id", "tenant_claim"],
            ),
        ] {
            let idp: IdpConfig = serde_yaml::from_str(yaml).expect("parses");
            assert_eq!(idp.retired_keys(), expected, "wrong keys for: {yaml}");
        }
    }

    #[test]
    fn an_older_hosts_entry_with_default_tenant_id_still_parses() {
        let native = r#"
hosts:
  a.example:
    issuer_url: https://kc.example/realms/a
    default_tenant_id: "00000000-0000-4000-8000-000000000001"
"#;
        let json_string = r#"
hosts: '{"a.example": {"issuer_url": "https://kc.example/realms/a", "default_tenant_id": ""}}'
"#;
        for yaml in [native, json_string] {
            let idp: IdpConfig = serde_yaml::from_str(yaml).expect("the retired key parses");
            assert!(
                idp.hosts["a.example"].retired_default_tenant_id.is_some(),
                "should mark the key: {yaml}"
            );
        }
    }

    #[test]
    fn default_return_to_admits_only_a_site_relative_path_without_a_fragment() {
        for ok in ["/", "/app?x=1"] {
            assert!(
                SiteRelativePath::try_from(ok.to_owned()).is_ok(),
                "should accept: {ok:?}"
            );
        }
        for bad in ["//evil.example", "/a#b", "https://x", "", "/a\nb"] {
            assert!(
                SiteRelativePath::try_from(bad.to_owned()).is_err(),
                "should reject: {bad:?}"
            );
        }

        let refused = serde_yaml::from_str::<AuthenticatorConfig>("default_return_to: //evil");
        assert!(
            refused.is_err(),
            "the config must not load an off-site default"
        );
    }

    #[test]
    fn the_dev_impersonation_switch_keeps_its_operator_key() {
        let cfg: AuthenticatorConfig =
            serde_yaml::from_str("override_enabled: true").expect("parses");
        assert!(cfg.dev_impersonation_enabled);
        assert!(!AuthenticatorConfig::default().dev_impersonation_enabled);
    }

    #[test]
    fn token_login_is_off_unless_the_operator_turns_it_on() {
        let cfg: AuthenticatorConfig =
            serde_yaml::from_str("token_login_enabled: true").expect("parses");
        assert!(cfg.token_login_enabled);
        assert!(!AuthenticatorConfig::default().token_login_enabled);
    }

    #[test]
    fn resolve_by_defaults_to_external_id() {
        let idp: IdpConfig = serde_yaml::from_str("{}").expect("parses");
        assert_eq!(idp.resolve_by, ResolveBy::ExternalId);

        let idp: IdpConfig = serde_yaml::from_str("resolve_by: email").expect("parses");
        assert_eq!(idp.resolve_by, ResolveBy::Email);
    }

    #[test]
    fn every_mode_literal_the_deploy_surfaces_emit_round_trips() {
        for (yaml, expected) in [
            ("resolve_by: external_id", ResolveBy::ExternalId),
            ("resolve_by: email", ResolveBy::Email),
        ] {
            let idp: IdpConfig = serde_yaml::from_str(yaml).expect("parses");
            assert_eq!(idp.resolve_by, expected, "{yaml}");
        }

        for bad in [
            "resolve_by: e-mail",
            "resolve_by: External_Id",
            "resolve_by: EMAIL",
        ] {
            assert!(
                serde_yaml::from_str::<IdpConfig>(bad).is_err(),
                "{bad} must not parse",
            );
        }
    }

    #[test]
    fn provisioning_is_refused_in_email_mode_rather_than_silently_inert() {
        let mut cfg = valid_config();
        cfg.idp.resolve_by = ResolveBy::Email;
        cfg.idp.local_login.clear();
        cfg.idp.provision_on_login = true;
        assert!(
            cfg.validate().is_err(),
            "the pair must be refused at boot, not discovered as blanket refusals",
        );

        cfg.idp.provision_on_login = false;
        assert!(cfg.validate().is_ok());
    }

    const TENANT: uuid::Uuid = uuid::Uuid::from_u128(0xa);
    const OTHER_TENANT: uuid::Uuid = uuid::Uuid::from_u128(0xb);

    fn source(source_type: &str, claim: &str) -> LoginSource {
        LoginSource {
            source_type: source_type.to_owned(),
            external_id_claim: claim.to_owned(),
        }
    }

    fn brokered(entries: &[(&str, &str, &str)]) -> BrokeredIdps {
        let by_alias = entries
            .iter()
            .map(|(alias, source_type, claim)| ((*alias).to_owned(), source(source_type, claim)))
            .collect();
        HashMap::from([(TENANT, by_alias)])
    }

    #[test]
    fn a_config_secret_that_still_sets_an_install_wide_source_key_boots_and_reports_it() {
        for (yaml, expected) in [
            ("source_type: faketest", vec!["source_type"]),
            ("source_type: \"\"", vec!["source_type"]),
            ("external_id_claim: sub", vec!["external_id_claim"]),
            (
                "source_type: ms-entra\nexternal_id_claim: idp_sub",
                vec!["source_type", "external_id_claim"],
            ),
        ] {
            let mut cfg = valid_config();
            let parsed: IdpConfig = serde_yaml::from_str(yaml).expect("the retired key parses");
            cfg.idp.retired_source_type = parsed.retired_source_type;
            cfg.idp.retired_external_id_claim = parsed.retired_external_id_claim;

            cfg.validate()
                .unwrap_or_else(|e| panic!("should boot with {yaml}: {e}"));
            assert_eq!(cfg.idp.retired_keys(), expected, "wrong keys for: {yaml}");
            assert_eq!(
                cfg.idp.login_sources(),
                valid_config().idp.login_sources(),
                "{yaml}"
            );
        }
    }

    #[test]
    fn a_retired_source_key_does_not_stand_in_for_the_per_tenant_tables() {
        let mut cfg = valid_config();
        cfg.idp.brokered_idps = HashMap::new();
        cfg.idp.local_login = HashMap::new();
        let parsed: IdpConfig =
            serde_yaml::from_str("source_type: ms-entra\nexternal_id_claim: idp_sub")
                .expect("parses");
        cfg.idp.retired_source_type = parsed.retired_source_type;
        cfg.idp.retired_external_id_claim = parsed.retired_external_id_claim;

        assert!(
            cfg.validate().is_err(),
            "external_id with no per-tenant source must not boot"
        );
    }

    #[test]
    fn local_login_parses_native_map_and_json_string_shapes() {
        let expected = HashMap::from([(TENANT, source("keycloak", "idp_sub"))]);
        for yaml in [
            "local_login:\n  00000000-0000-0000-0000-00000000000a:\n    source_type: keycloak\n    external_id_claim: idp_sub",
            r#"local_login: '{"00000000-0000-0000-0000-00000000000a": {"source_type": "keycloak", "external_id_claim": "idp_sub"}}'"#,
        ] {
            let idp: IdpConfig = serde_yaml::from_str(yaml).expect("parses");
            assert_eq!(idp.local_login, expected, "wrong map for: {yaml}");
        }

        let idp: IdpConfig = serde_yaml::from_str("local_login: \"\"").expect("empty parses");
        assert!(idp.local_login.is_empty());

        for bad in [
            "local_login: '{broken'",
            r#"local_login: '{"tenant-a": {"source_type": "keycloak", "external_id_claim": "sub"}}'"#,
            r#"local_login: '{"00000000-0000-0000-0000-00000000000a": {"source_type": "keycloak"}}'"#,
            r#"local_login: '{"00000000-0000-0000-0000-00000000000a": {"source_type": "x", "external_id_claim": "y", "alias": "z"}}'"#,
        ] {
            assert!(
                serde_yaml::from_str::<IdpConfig>(bad).is_err(),
                "should reject: {bad}"
            );
        }
    }

    #[test]
    fn the_login_sources_hold_both_per_tenant_tables() {
        let mut idp = valid_config().idp;
        idp.brokered_idps = brokered(&[("github", "github", "idp_sub")]);
        idp.local_login
            .insert(OTHER_TENANT, source("keycloak", "idp_sub"));

        let sources = idp.login_sources();

        assert_eq!(sources.brokered_idps, idp.brokered_idps);
        assert_eq!(sources.local_login, idp.local_login);
    }

    #[test]
    fn the_per_tenant_sources_are_validated_at_boot() {
        let with = |by_alias: &[(&str, &str, &str)], local: &[(uuid::Uuid, &str, &str)]| {
            let mut cfg = valid_config();
            cfg.idp.brokered_idps = if by_alias.is_empty() {
                HashMap::new()
            } else {
                brokered(by_alias)
            };
            cfg.idp.local_login = local
                .iter()
                .map(|(tenant, source_type, claim)| (*tenant, source(source_type, claim)))
                .collect();
            cfg
        };
        let email = |mut cfg: AuthenticatorConfig| {
            cfg.idp.resolve_by = ResolveBy::Email;
            cfg
        };

        for (case, cfg) in [
            (
                "brokered IdPs only",
                with(
                    &[
                        ("entra", "ms-entra", "idp_sub"),
                        ("github", "github", "idp_sub"),
                    ],
                    &[],
                ),
            ),
            (
                "local login only",
                with(&[], &[(TENANT, "keycloak", "sub")]),
            ),
            (
                "brokered and local login in one tenant",
                with(
                    &[("entra", "ms-entra", "idp_sub")],
                    &[(TENANT, "keycloak", "idp_sub")],
                ),
            ),
            (
                "local login in two tenants",
                with(
                    &[],
                    &[
                        (TENANT, "keycloak", "sub"),
                        (OTHER_TENANT, "keycloak", "sub"),
                    ],
                ),
            ),
            ("email mode without sources", email(with(&[], &[]))),
        ] {
            assert!(cfg.validate().is_ok(), "should accept: {case}");
        }

        for (case, cfg) in [
            ("external_id mode without sources", with(&[], &[])),
            ("empty alias", with(&[(" ", "ms-entra", "idp_sub")], &[])),
            (
                "empty brokered source type",
                with(&[("entra", "", "idp_sub")], &[]),
            ),
            (
                "empty brokered claim",
                with(&[("entra", "ms-entra", " ")], &[]),
            ),
            ("tenant without IdPs", {
                let mut cfg = with(&[], &[(TENANT, "keycloak", "sub")]);
                cfg.idp.brokered_idps = HashMap::from([(TENANT, HashMap::new())]);
                cfg
            }),
            (
                "empty local source type",
                with(&[], &[(TENANT, " ", "sub")]),
            ),
            ("empty local claim", with(&[], &[(TENANT, "keycloak", "")])),
            (
                "email mode with brokered IdPs",
                email(with(&[("entra", "ms-entra", "idp_sub")], &[])),
            ),
            (
                "email mode with local login",
                email(with(&[], &[(TENANT, "keycloak", "sub")])),
            ),
        ] {
            assert!(cfg.validate().is_err(), "should reject: {case}");
        }
    }

    #[test]
    fn brokered_idps_parses_native_map_and_json_string_shapes() {
        let expected = brokered(&[("entra", "ms-entra", "idp_sub")]);
        for yaml in [
            "brokered_idps:\n  00000000-0000-0000-0000-00000000000a:\n    entra:\n      source_type: ms-entra\n      external_id_claim: idp_sub",
            r#"brokered_idps: '{"00000000-0000-0000-0000-00000000000a": {"entra": {"source_type": "ms-entra", "external_id_claim": "idp_sub"}}}'"#,
        ] {
            let idp: IdpConfig = serde_yaml::from_str(yaml).expect("parses");
            assert_eq!(idp.brokered_idps, expected, "wrong map for: {yaml}");
        }

        let idp: IdpConfig = serde_yaml::from_str("brokered_idps: \"\"").expect("empty parses");
        assert!(idp.brokered_idps.is_empty());

        for bad in [
            "brokered_idps: '{broken'",
            r#"brokered_idps: '{"entra": {"source_type": "ms-entra", "external_id_claim": "idp_sub"}}'"#,
            r#"brokered_idps: '{"00000000-0000-0000-0000-00000000000a": {"entra": {"source_type": "ms-entra"}}}'"#,
            r#"brokered_idps: '{"00000000-0000-0000-0000-00000000000a": {"entra": {"source_type": "x", "external_id_claim": "y", "tenant": "z"}}}'"#,
        ] {
            assert!(
                serde_yaml::from_str::<IdpConfig>(bad).is_err(),
                "should reject: {bad}"
            );
        }
    }

    #[test]
    fn csrf_origins_parse_from_a_list_or_one_env_string() {
        let expected = vec![
            "https://a.example".to_owned(),
            "https://b.example".to_owned(),
        ];
        for raw in [
            serde_json::json!(["https://a.example", "https://b.example"]),
            serde_json::json!("https://a.example https://b.example"),
        ] {
            let cfg: AuthenticatorConfig =
                serde_json::from_value(serde_json::json!({ "csrf_origins": raw }))
                    .expect("csrf_origins parses");
            assert_eq!(cfg.csrf_origins, expected, "for {raw}");
        }
    }

    #[test]
    fn only_the_tenant_of_a_suspended_host_is_suspended() {
        let idp: IdpConfig = serde_yaml::from_str(
            r#"
hosts: '{"a.example": {"issuer_url": "https://kc.example/realms/a", "tenant_id": "00000000-0000-4000-8000-00000000000a", "suspended": true},
         "b.example": {"issuer_url": "https://kc.example/realms/b", "tenant_id": "00000000-0000-4000-8000-00000000000b"}}'
"#,
        )
        .expect("host map parses");
        let (a, b) = (
            uuid::Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_000a),
            uuid::Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_000b),
        );

        assert_eq!(idp.suspended_tenants(), vec![a]);
        assert!(idp.is_suspended(a));
        assert!(!idp.is_suspended(b));
        assert!(idp.is_suspended_str(&a.to_string()));
        assert!(!idp.is_suspended_str(&b.to_string()));
        assert!(!idp.is_suspended_str("not-a-uuid"));
        assert!(IdpConfig::default().suspended_tenants().is_empty());
    }

    #[test]
    fn idp_hosts_parses_native_map_and_json_string_shapes() {
        let yaml = r#"
issuer_url: ""
client_id: ""
hosts:
  a.example:
    issuer_url: https://kc.example/realms/a
    client_id: client-a
    client_secret: s3cret
"#;
        let idp: IdpConfig = serde_yaml::from_str(yaml).expect("map shape parses");
        assert_eq!(idp.hosts.len(), 1);
        assert_eq!(
            idp.hosts["a.example"].issuer_url,
            "https://kc.example/realms/a"
        );

        let yaml = r#"
hosts: '{"b.example": {"issuer_url": "https://kc.example/realms/b", "client_id": "client-b", "tenant_id": "00000000-0000-4000-8000-00000000000b"}}'
"#;
        let idp: IdpConfig = serde_yaml::from_str(yaml).expect("JSON-string shape parses");
        assert_eq!(idp.hosts["b.example"].client_id, "client-b");
        assert_eq!(
            idp.hosts["b.example"].tenant_id,
            "00000000-0000-4000-8000-00000000000b".parse().ok()
        );

        let idp: IdpConfig = serde_yaml::from_str("hosts: \"\"").expect("empty string parses");
        assert!(idp.hosts.is_empty());

        assert!(serde_yaml::from_str::<IdpConfig>("hosts: '{broken'").is_err());
    }

    #[test]
    fn an_empty_optional_idp_value_reads_as_absent() {
        use secrecy::ExposeSecret;

        for (yaml, expected) in [
            ("{}", None),
            ("{ client_secret: '', redirect_uri: '' }", None),
            ("{ client_secret: x, redirect_uri: x }", Some("x")),
        ] {
            let host: HostIdpConfig = serde_yaml::from_str(yaml).expect("host entry parses");
            let secret = host.client_secret.as_ref().map(ExposeSecret::expose_secret);
            assert_eq!(secret, expected, "host client_secret for {yaml}");
            assert_eq!(
                host.redirect_uri.as_deref(),
                expected,
                "redirect_uri for {yaml}"
            );
        }

        for (yaml, expected) in [
            ("{}", None),
            ("{ client_secret: '', extra_ca_cert_path: '' }", None),
            ("{ client_secret: x, extra_ca_cert_path: x }", Some("x")),
        ] {
            let idp: IdpConfig = serde_yaml::from_str(yaml).expect("idp section parses");
            let secret = idp.client_secret.as_ref().map(ExposeSecret::expose_secret);
            assert_eq!(secret, expected, "client_secret for {yaml}");
            assert_eq!(
                idp.extra_ca_cert_path.as_deref(),
                expected,
                "ca path for {yaml}"
            );
        }
    }

    #[test]
    fn flat_issuer_fields_required_only_without_a_hosts_map() {
        let mut cfg = valid_config();
        cfg.idp.issuer_url = String::new();
        assert!(cfg.validate().is_err(), "flat issuer_url required");

        let entry = HostIdpConfig {
            issuer_url: "https://kc.example/realms/a".to_owned(),
            client_id: "client-a".to_owned(),
            tenant_id: Some(uuid::Uuid::from_u128(0xa)),
            ..HostIdpConfig::default()
        };
        let mut cfg = valid_config();
        cfg.idp.issuer_url = String::new();
        cfg.idp.client_id = String::new();
        cfg.idp.hosts = HashMap::from([("a.example".to_owned(), entry.clone())]);
        assert!(
            cfg.validate().is_ok(),
            "map replaces the flat client fields"
        );

        cfg.redirect_uri = String::new();
        assert!(
            cfg.validate().is_err(),
            "a host needs a callback of its own or the flat one"
        );
        cfg.idp.hosts.get_mut("a.example").unwrap().redirect_uri =
            Some("https://a.example/auth/callback".to_owned());
        assert!(
            cfg.validate().is_ok(),
            "a host callback replaces the flat redirect_uri"
        );

        let mut cfg = valid_config();
        cfg.idp.hosts = HashMap::from([(
            "a.example".to_owned(),
            HostIdpConfig {
                issuer_url: String::new(),
                ..entry.clone()
            },
        )]);
        assert!(cfg.validate().is_err(), "entry issuer_url required");

        let mut cfg = valid_config();
        cfg.idp.hosts = HashMap::from([(
            "a.example".to_owned(),
            HostIdpConfig {
                tenant_id: None,
                ..entry.clone()
            },
        )]);
        assert!(
            cfg.validate().is_err(),
            "a host without a tenant would accept a token of any tenant"
        );

        let mut cfg = valid_config();
        cfg.idp.hosts = HashMap::from([(
            "a.example".to_owned(),
            HostIdpConfig {
                client_secret: Some(SecretString::from("inline".to_owned())),
                client_secret_env: Some("TENANT_A_SECRET".to_owned()),
                ..entry.clone()
            },
        )]);
        assert!(
            cfg.validate().is_err(),
            "a host takes its client secret from one source"
        );

        for bad in ["https://a.example", "a.example:8443", "a.example/x", "a b"] {
            let mut cfg = valid_config();
            cfg.idp.hosts = HashMap::from([(bad.to_owned(), entry.clone())]);
            assert!(cfg.validate().is_err(), "should reject key {bad:?}");
        }
    }

    #[test]
    fn every_service_must_name_the_tenant_uuids_it_may_mint_for() {
        let service = |tenants: &[&str]| ServiceRegistryEntry {
            public_key_paths: vec!["svc.pub.pem".to_owned()],
            tenants: tenants.iter().map(|t| (*t).to_owned()).collect(),
            ..ServiceRegistryEntry::default()
        };
        let config_with = |entry: ServiceRegistryEntry| {
            let mut cfg = valid_config();
            cfg.service_tokens.audience = "http://authn:8093/internal/token".to_owned();
            cfg.service_tokens.services = HashMap::from([("svc".to_owned(), entry)]);
            cfg
        };

        assert!(
            config_with(service(&["00000000-0000-4000-8000-00000000000a"]))
                .validate()
                .is_ok()
        );
        for bad in [&[][..], &["tenant-a"][..], &[""][..]] {
            assert!(
                config_with(service(bad)).validate().is_err(),
                "should reject tenants {bad:?}"
            );
        }

        let entry: ServiceRegistryEntry = serde_yaml::from_str(
            "tenants: \"00000000-0000-4000-8000-00000000000a 00000000-0000-4000-8000-00000000000b\"",
        )
        .expect("a space-separated env string parses");
        assert_eq!(entry.tenants.len(), 2);
    }

    #[test]
    fn dev_config_service_tokens_deserialize_and_build() {
        use p256::SecretKey;
        use p256::elliptic_curve::Generate as _;
        use p256::pkcs8::{EncodePublicKey as _, LineEnding};

        let raw = include_str!("../config/insight.yaml");
        let host: Host = serde_yaml::from_str(raw).expect("dev config deserializes");
        let mut st = host.gears.authenticator.config.service_tokens;

        assert_eq!(st.token_bind_addr, "0.0.0.0:8093");
        assert!(st.audience.contains("/internal/token"));
        let testclient = st.services.get("testclient").expect("testclient entry");
        assert_eq!(testclient.public_key_paths, vec!["testclient.pub.pem"]);
        assert_eq!(
            testclient.tenants,
            vec!["00000000-df51-5b42-9538-d2b56b7ee953"]
        );
        assert!(
            testclient.public_keys.is_empty(),
            "no key material should be committed inline in the dev config"
        );

        let dir = std::env::temp_dir().join(format!("authn-svc-key-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pub_pem = SecretKey::generate()
            .public_key()
            .to_public_key_pem(LineEnding::LF)
            .unwrap();
        std::fs::write(dir.join("testclient.pub.pem"), &pub_pem).unwrap();
        st.public_key_dir = dir.to_string_lossy().into_owned();

        crate::service_token::ServiceRegistry::build(&st)
            .expect("dev registry builds once public_key_paths resolve");
        std::fs::remove_dir_all(&dir).ok();
    }
}
