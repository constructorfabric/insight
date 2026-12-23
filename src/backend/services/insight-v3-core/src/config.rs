use std::collections::BTreeMap;

use secrecy::{ExposeSecret as _, SecretString};
use serde::Deserialize;
use thiserror::Error;
use uuid::Uuid;

use insight_external_sources::{
    ExternalSourceConfig, ExternalSourceRegistry, ExternalSourceRegistryError,
};

const DEFAULT_CLICKHOUSE_DATABASE: &str = "insight";
const DEFAULT_IDENTITY_DATABASE: &str = "identity";
const DEFAULT_DATASETS_DATABASE: &str = "insight_datasets";
const DEFAULT_DATASET_PREVIEW_ROWS: u64 = 200;
const MAX_DATASET_PREVIEW_ROWS: u64 = 500;
const MAX_DATASET_LEASE_SECS: i64 = 3600;
const DEFAULT_CHAT_MODEL: &str = "claude-sonnet-5";
const DEFAULT_MCP_BIND_ADDR: &str = "0.0.0.0:8087";
const DEFAULT_DELIVERY_ATTEMPTS: u32 = 5;
const DEFAULT_DELIVERY_BACKOFF_SECS: u64 = 30;
const DEFAULT_DELIVERY_TIMEOUT_SECS: u64 = 10;
const DEFAULT_DELIVERY_CONCURRENCY: usize = 4;
const MAX_DESTINATION_NAME_CHARS: usize = 128;

/// It binds a second port because the gears api-gateway authenticates the REST
/// router against its own audience, which an MCP access token does not carry.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub(crate) struct McpConfig {
    pub(crate) enabled: bool,
    pub(crate) bind_addr: String,
    pub(crate) public_url: String,
    pub(crate) jwks_url: String,
    pub(crate) allow_insecure_private_network: bool,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind_addr: DEFAULT_MCP_BIND_ADDR.to_owned(),
            public_url: String::new(),
            jwks_url: String::new(),
            allow_insecure_private_network: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "provider", rename_all = "lowercase")]
pub(crate) enum DestinationConfig {
    Discord {
        webhook_url: SecretString,
    },
    Telegram {
        bot_token: SecretString,
        #[serde(deserialize_with = "text_or_number")]
        chat_id: String,
    },
    Slack {
        bot_token: SecretString,
        channel: String,
    },
    Zulip {
        site_url: String,
        bot_email: String,
        api_key: SecretString,
        stream: String,
        topic: String,
    },
}

impl DestinationConfig {
    pub(crate) fn provider(&self) -> DestinationProvider {
        match self {
            Self::Discord { .. } => DestinationProvider::Discord,
            Self::Telegram { .. } => DestinationProvider::Telegram,
            Self::Slack { .. } => DestinationProvider::Slack,
            Self::Zulip { .. } => DestinationProvider::Zulip,
        }
    }

    fn check(&self, name: &str) -> Result<(), ConfigError> {
        let field = |field: &'static str| ConfigError::AlertDestinationField {
            name: name.to_owned(),
            field,
        };
        match self {
            Self::Discord { webhook_url } => {
                if !is_https_or_loopback_http_url(webhook_url.expose_secret()) {
                    return Err(field("webhook_url"));
                }
            }
            Self::Telegram { bot_token, chat_id } => {
                if bot_token.expose_secret().trim().is_empty() {
                    return Err(field("bot_token"));
                }
                if chat_id.trim().is_empty() {
                    return Err(field("chat_id"));
                }
            }
            Self::Slack { bot_token, channel } => {
                if bot_token.expose_secret().trim().is_empty() {
                    return Err(field("bot_token"));
                }
                if channel.trim().is_empty() {
                    return Err(field("channel"));
                }
            }
            Self::Zulip {
                site_url,
                bot_email,
                api_key,
                stream,
                topic,
            } => {
                if !is_https_or_loopback_http_url(site_url) {
                    return Err(field("site_url"));
                }
                if bot_email.trim().is_empty() {
                    return Err(field("bot_email"));
                }
                if api_key.expose_secret().trim().is_empty() {
                    return Err(field("api_key"));
                }
                if stream.trim().is_empty() {
                    return Err(field("stream"));
                }
                if topic.trim().is_empty() {
                    return Err(field("topic"));
                }
            }
        }

        Ok(())
    }
}

fn text_or_number<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Written {
        Text(String),
        Number(i64),
    }

    Ok(match Written::deserialize(deserializer)? {
        Written::Text(text) => text,
        Written::Number(number) => number.to_string(),
    })
}

fn is_https_or_loopback_http_url(value: &str) -> bool {
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    let loopback = match url.host() {
        Some(url::Host::Domain(host)) => host == "localhost",
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    };

    url.scheme() == "https" || (url.scheme() == "http" && loopback)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum DestinationProvider {
    Discord,
    Telegram,
    Slack,
    Zulip,
}

impl DestinationProvider {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Discord => "discord",
            Self::Telegram => "telegram",
            Self::Slack => "slack",
            Self::Zulip => "zulip",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub(crate) struct ScoringNightlyConfig {
    pub(crate) enabled: bool,
    pub(crate) redis_url: SecretString,
    pub(crate) redis_password: Option<SecretString>,
    pub(crate) pattern: String,
    pub(crate) lock_secs: u64,
    pub(crate) attempts: u32,
    pub(crate) backoff_secs: u64,
    pub(crate) tenants: String,
}

impl Default for ScoringNightlyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            redis_url: SecretString::from(String::new()),
            redis_password: None,
            pattern: "0 3 * * *".to_owned(),
            lock_secs: 1800,
            attempts: 3,
            backoff_secs: 600,
            tenants: String::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub(crate) struct ScoringConfig {
    pub(crate) runs_kept: u64,
    pub(crate) window_days: u32,
}

impl Default for ScoringConfig {
    fn default() -> Self {
        Self {
            runs_kept: crate::domain::scoring::DEFAULT_RUNS_KEPT,
            window_days: crate::domain::scoring::DEFAULT_WINDOW_DAYS,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub(crate) struct AlertsConfig {
    pub(crate) enabled: bool,
    pub(crate) redis_url: SecretString,
    pub(crate) redis_password: Option<SecretString>,
    pub(crate) destinations: BTreeMap<String, DestinationConfig>,
    pub(crate) min_interval_secs: u32,
    pub(crate) max_interval_secs: u32,
    pub(crate) max_rules: u64,
    pub(crate) evaluation_concurrency: usize,
    pub(crate) evaluation_lock_secs: u64,
    pub(crate) notifications_kept_per_rule: u64,
    pub(crate) delivery_attempts: u32,
    pub(crate) delivery_backoff_secs: u64,
    pub(crate) delivery_timeout_secs: u64,
    pub(crate) delivery_concurrency: usize,
}

impl Default for AlertsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            redis_url: SecretString::from(String::new()),
            redis_password: None,
            destinations: BTreeMap::new(),
            min_interval_secs: crate::domain::alerts::rule::DEFAULT_MIN_INTERVAL_SECS,
            max_interval_secs: crate::domain::alerts::rule::DEFAULT_MAX_INTERVAL_SECS,
            max_rules: crate::domain::alerts::rule::DEFAULT_MAX_RULES,
            evaluation_concurrency: crate::domain::alerts::rule::DEFAULT_EVALUATION_CONCURRENCY,
            evaluation_lock_secs: crate::domain::alerts::rule::DEFAULT_EVALUATION_LOCK_SECS,
            notifications_kept_per_rule:
                crate::domain::alerts::rule::DEFAULT_NOTIFICATIONS_KEPT_PER_RULE,
            delivery_attempts: DEFAULT_DELIVERY_ATTEMPTS,
            delivery_backoff_secs: DEFAULT_DELIVERY_BACKOFF_SECS,
            delivery_timeout_secs: DEFAULT_DELIVERY_TIMEOUT_SECS,
            delivery_concurrency: DEFAULT_DELIVERY_CONCURRENCY,
        }
    }
}

impl AlertsConfig {
    pub(crate) fn limits(&self) -> crate::domain::alerts::Limits {
        crate::domain::alerts::Limits {
            min_interval_secs: self.min_interval_secs,
            max_interval_secs: self.max_interval_secs,
            max_rules: self.max_rules,
        }
    }

    pub(crate) fn destinations(&self) -> crate::domain::alerts::Destinations {
        crate::domain::alerts::Destinations::new(
            self.destinations
                .iter()
                .map(|(name, destination)| {
                    (name.clone(), destination.provider().as_str().to_owned())
                })
                .collect(),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Host {
    Standalone,
    SecondGear,
}

#[derive(Debug)]
pub(crate) enum Decision {
    Off,
    On(Box<GearConfig>),
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub(crate) struct GearConfig {
    pub(crate) enabled: bool,
    pub(crate) route_prefix: String,
    pub(crate) clickhouse_url: String,
    pub(crate) clickhouse_database: String,
    pub(crate) identity_database: String,
    pub(crate) datasets_database: String,
    pub(crate) dataset_preview_rows: u64,
    pub(crate) dataset_lease_secs: i64,
    pub(crate) clickhouse_cluster_mode: bool,
    pub(crate) clickhouse_cluster_name: String,
    pub(crate) clickhouse_user: Option<String>,
    pub(crate) clickhouse_password: Option<SecretString>,
    pub(crate) clickhouse_query_user: Option<String>,
    pub(crate) clickhouse_query_password: Option<SecretString>,
    pub(crate) clickhouse_query: insight_clickhouse::QueryBounds,
    pub(crate) anthropic_token: SecretString,
    pub(crate) chat_model: String,
    pub(crate) database_url: SecretString,
    pub(crate) identity_url: String,
    pub(crate) analytics_url: String,
    pub(crate) service_name: String,
    pub(crate) service_token_endpoint: String,
    pub(crate) service_private_key_path: String,
    pub(crate) tenant_id: String,
    pub(crate) mcp: McpConfig,
    pub(crate) alerts: AlertsConfig,
    pub(crate) scoring_nightly: ScoringNightlyConfig,
    pub(crate) scoring: ScoringConfig,
    pub(crate) external_sources: Vec<ExternalSourceConfig>,
}

impl Default for GearConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            route_prefix: String::new(),
            clickhouse_url: String::new(),
            clickhouse_database: DEFAULT_CLICKHOUSE_DATABASE.to_owned(),
            identity_database: DEFAULT_IDENTITY_DATABASE.to_owned(),
            datasets_database: DEFAULT_DATASETS_DATABASE.to_owned(),
            dataset_preview_rows: DEFAULT_DATASET_PREVIEW_ROWS,
            dataset_lease_secs: crate::domain::datasets::LEASE_SECS,
            clickhouse_cluster_mode: false,
            clickhouse_cluster_name: String::new(),
            clickhouse_user: None,
            clickhouse_password: None,
            clickhouse_query_user: None,
            clickhouse_query_password: None,
            clickhouse_query: insight_clickhouse::QueryBounds::default(),
            anthropic_token: SecretString::from(String::new()),
            chat_model: DEFAULT_CHAT_MODEL.to_owned(),
            database_url: SecretString::from(String::new()),
            identity_url: String::new(),
            analytics_url: String::new(),
            service_name: "insight-v3".to_owned(),
            service_token_endpoint: String::new(),
            service_private_key_path: String::new(),
            tenant_id: String::new(),
            mcp: McpConfig::default(),
            alerts: AlertsConfig::default(),
            scoring_nightly: ScoringNightlyConfig::default(),
            scoring: ScoringConfig::default(),
            external_sources: Vec::new(),
        }
    }
}

pub(crate) struct StoreConfig {
    clickhouse: insight_clickhouse::Client,
    datasets_database: String,
    database_url: SecretString,
    install_tenant: Option<Uuid>,
}

impl StoreConfig {
    pub(crate) fn clickhouse(&self) -> &insight_clickhouse::Client {
        &self.clickhouse
    }

    pub(crate) fn datasets_database(&self) -> &str {
        &self.datasets_database
    }

    pub(crate) fn database_url(&self) -> &SecretString {
        &self.database_url
    }

    pub(crate) fn install_tenant(&self) -> Option<Uuid> {
        self.install_tenant
    }
}

pub(crate) struct ServiceCredential<'a> {
    pub(crate) name: &'a str,
    pub(crate) endpoint: &'a str,
    pub(crate) key_path: &'a str,
}

#[derive(Debug)]
pub(crate) struct ValidatedConfig {
    route_prefix: String,
    clickhouse_url: String,
    clickhouse_database: String,
    identity_database: String,
    datasets_database: String,
    dataset_preview_rows: u64,
    dataset_lease_secs: i64,
    topology: insight_clickhouse::Topology,
    clickhouse_writer: Credentials,
    clickhouse_query: Credentials,
    query_bounds: insight_clickhouse::QueryBounds,
    anthropic_token: SecretString,
    chat_model: String,
    database_url: SecretString,
    identity_url: String,
    analytics_url: String,
    service_name: String,
    service_token_endpoint: String,
    service_private_key_path: String,
    install_tenant: Option<crate::domain::access::TenantId>,
    mcp: McpConfig,
    alerts: AlertsConfig,
    scoring_nightly: ScoringNightlyConfig,
    scoring_tenants: Vec<crate::domain::access::TenantId>,
    scoring: ScoringConfig,
    external_sources: ExternalSourceRegistry,
}

impl ValidatedConfig {
    pub(crate) fn scoring_tenants(&self) -> &[crate::domain::access::TenantId] {
        &self.scoring_tenants
    }

    pub(crate) fn install_tenant(&self) -> Option<crate::domain::access::TenantId> {
        self.install_tenant
    }

    pub(crate) fn route_prefix(&self) -> &str {
        &self.route_prefix
    }

    pub(crate) fn clickhouse_query_client(&self) -> insight_clickhouse::Client {
        let config =
            insight_clickhouse::Config::new(&self.clickhouse_url, &self.clickhouse_database)
                .with_query_bounds(self.query_bounds)
                .with_topology(self.topology)
                .with_auth(
                    &self.clickhouse_query.user,
                    self.clickhouse_query.password.expose_secret(),
                );

        insight_clickhouse::Client::new(config)
    }

    pub(crate) fn anthropic_token(&self) -> &SecretString {
        &self.anthropic_token
    }

    pub(crate) fn chat_model(&self) -> String {
        self.chat_model.clone()
    }

    pub(crate) fn database_url(&self) -> &SecretString {
        &self.database_url
    }

    pub(crate) fn mcp(&self) -> &McpConfig {
        &self.mcp
    }

    pub(crate) fn alerts(&self) -> &AlertsConfig {
        &self.alerts
    }

    pub(crate) fn scoring_nightly(&self) -> &ScoringNightlyConfig {
        &self.scoring_nightly
    }

    pub(crate) fn scoring(&self) -> &ScoringConfig {
        &self.scoring
    }

    pub(crate) fn external_sources(&self) -> &ExternalSourceRegistry {
        &self.external_sources
    }

    pub(crate) fn identity_url(&self) -> &str {
        &self.identity_url
    }

    pub(crate) fn analytics_url(&self) -> &str {
        self.analytics_url.trim_end_matches('/')
    }

    pub(crate) fn service_credential(&self) -> Option<ServiceCredential<'_>> {
        if self.service_token_endpoint.is_empty() {
            return None;
        }
        Some(ServiceCredential {
            name: &self.service_name,
            endpoint: &self.service_token_endpoint,
            key_path: &self.service_private_key_path,
        })
    }

    pub(crate) fn clickhouse_database(&self) -> &str {
        &self.clickhouse_database
    }

    pub(crate) fn identity_database(&self) -> &str {
        &self.identity_database
    }

    pub(crate) fn datasets_database(&self) -> String {
        self.datasets_database.clone()
    }

    pub(crate) fn dataset_preview_rows(&self) -> u64 {
        self.dataset_preview_rows
    }

    pub(crate) fn dataset_lease(&self) -> crate::domain::datasets::Lease {
        crate::domain::datasets::Lease::of_seconds(self.dataset_lease_secs)
    }

    pub(crate) fn datasets_client(&self) -> insight_clickhouse::Client {
        let config = insight_clickhouse::Config::new(&self.clickhouse_url, &self.datasets_database)
            .with_query_bounds(self.query_bounds)
            .with_topology(self.topology)
            .with_auth(
                &self.clickhouse_writer.user,
                self.clickhouse_writer.password.expose_secret(),
            );

        insight_clickhouse::Client::new(config)
    }
}

impl GearConfig {
    pub(crate) fn decide(
        section: Option<&serde_json::Value>,
        host: Host,
    ) -> Result<Decision, ConfigLoadError> {
        let Some(raw) = section else {
            return match host {
                Host::Standalone => Err(ConfigLoadError::MissingSection),
                Host::SecondGear => Ok(Decision::Off),
            };
        };
        let config = serde_json::from_value::<Self>(raw.clone())?;
        if !config.enabled {
            return Ok(Decision::Off);
        }
        if host == Host::SecondGear && config.route_prefix.is_empty() {
            return Err(ConfigLoadError::Invalid(ConfigError::RoutePrefixRequired));
        }

        Ok(Decision::On(Box::new(config)))
    }

    pub(crate) fn section(app: &toolkit::bootstrap::AppConfig) -> Option<&serde_json::Value> {
        app.gears
            .get("insight-v3-core")
            .and_then(|gear| gear.get("config"))
    }

    fn topology(&self) -> insight_clickhouse::Topology {
        insight_clickhouse::Topology::new(
            self.clickhouse_cluster_mode,
            &self.clickhouse_cluster_name,
        )
    }

    pub(crate) fn validate_stores(self) -> Result<StoreConfig, ConfigError> {
        require_non_empty("clickhouse_url", &self.clickhouse_url)?;
        require_non_empty("clickhouse_database", &self.clickhouse_database)?;
        validate_datasets_database(&self.datasets_database, &self.clickhouse_database)?;
        require_non_empty("database_url", self.database_url.expose_secret())?;
        let install_tenant = parse_install_tenant(&self.tenant_id)?;
        let topology = self.topology();
        let writer = Credentials::parse(
            self.clickhouse_user,
            self.clickhouse_password,
            ConfigError::MissingCredentials,
        )?;
        let clickhouse =
            insight_clickhouse::Config::new(&self.clickhouse_url, &self.clickhouse_database)
                .with_query_bounds(self.clickhouse_query)
                .with_topology(topology)
                .with_auth(&writer.user, writer.password.expose_secret());

        Ok(StoreConfig {
            clickhouse: insight_clickhouse::Client::new(clickhouse),
            datasets_database: self.datasets_database,
            database_url: self.database_url,
            install_tenant,
        })
    }

    pub(crate) fn validate(self) -> Result<ValidatedConfig, ConfigError> {
        validate_route_prefix(&self.route_prefix)?;
        require_non_empty("clickhouse_url", &self.clickhouse_url)?;
        require_non_empty("clickhouse_database", &self.clickhouse_database)?;
        require_non_empty("identity_database", &self.identity_database)?;
        validate_datasets_database(&self.datasets_database, &self.clickhouse_database)?;
        if self.dataset_preview_rows == 0 || self.dataset_preview_rows > MAX_DATASET_PREVIEW_ROWS {
            return Err(ConfigError::PreviewRows(MAX_DATASET_PREVIEW_ROWS));
        }
        if self.dataset_lease_secs <= 0 || self.dataset_lease_secs > MAX_DATASET_LEASE_SECS {
            return Err(ConfigError::LeaseSecs(MAX_DATASET_LEASE_SECS));
        }
        require_non_empty("chat_model", &self.chat_model)?;
        require_non_empty("database_url", self.database_url.expose_secret())?;
        require_non_empty("identity_url", &self.identity_url)?;
        let topology = self.topology();
        let clickhouse_writer = Credentials::parse(
            self.clickhouse_user,
            self.clickhouse_password,
            ConfigError::MissingCredentials,
        )?;
        let clickhouse_query = Credentials::parse(
            self.clickhouse_query_user,
            self.clickhouse_query_password,
            ConfigError::MissingQueryCredentials,
        )?;
        validate_mcp(&self.mcp)?;
        let install_tenant = parse_install_tenant(&self.tenant_id)?;
        validate_service_credential(&self.service_token_endpoint, &self.service_private_key_path)?;
        if install_tenant.is_none() && self.mcp.enabled {
            return Err(ConfigError::NoTenantForWork);
        }
        let alerts = validate_alerts(self.alerts)?;
        let scoring_nightly = validate_scoring_nightly(self.scoring_nightly, &alerts)?;
        let scoring_tenants = parse_scoring_tenants(&scoring_nightly.tenants)?;
        let scores_nightly = scoring_nightly.enabled
            && !scoring_nightly.redis_url.expose_secret().is_empty()
            && !self.service_token_endpoint.is_empty();
        if scores_nightly && scoring_tenants.is_empty() {
            return Err(ConfigError::NoScoringTenants);
        }
        let scoring = validate_scoring(self.scoring)?;
        let external_sources = ExternalSourceRegistry::new(&self.external_sources)
            .map_err(ConfigError::ExternalSources)?;

        Ok(ValidatedConfig {
            route_prefix: self.route_prefix,
            clickhouse_url: self.clickhouse_url,
            clickhouse_database: self.clickhouse_database,
            identity_database: self.identity_database,
            datasets_database: self.datasets_database,
            dataset_preview_rows: self.dataset_preview_rows,
            dataset_lease_secs: self.dataset_lease_secs,
            topology,
            clickhouse_writer,
            clickhouse_query,
            query_bounds: self.clickhouse_query,
            anthropic_token: self.anthropic_token,
            chat_model: self.chat_model,
            database_url: self.database_url,
            identity_url: self.identity_url,
            analytics_url: self.analytics_url,
            service_name: self.service_name,
            service_token_endpoint: self.service_token_endpoint,
            service_private_key_path: self.service_private_key_path,
            install_tenant: install_tenant.and_then(crate::domain::access::TenantId::new),
            mcp: self.mcp,
            alerts,
            scoring_nightly,
            scoring_tenants,
            scoring,
            external_sources,
        })
    }
}

fn parse_scoring_tenants(raw: &str) -> Result<Vec<crate::domain::access::TenantId>, ConfigError> {
    let mut tenants = Vec::new();
    for item in raw
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
    {
        let tenant = Uuid::parse_str(item)
            .ok()
            .and_then(crate::domain::access::TenantId::new)
            .ok_or(ConfigError::ScoringTenant)?;
        if !tenants.contains(&tenant) {
            tenants.push(tenant);
        }
    }

    Ok(tenants)
}

fn validate_datasets_database(datasets: &str, warehouse: &str) -> Result<(), ConfigError> {
    let is_identifier = !datasets.is_empty()
        && datasets
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_');
    if !is_identifier {
        return Err(ConfigError::DatasetsDatabaseName);
    }
    if datasets == warehouse {
        return Err(ConfigError::DatasetsDatabaseIsTheWarehouse);
    }

    Ok(())
}

fn validate_route_prefix(prefix: &str) -> Result<(), ConfigError> {
    let Some(segment) = prefix.strip_prefix('/') else {
        return if prefix.is_empty() {
            Ok(())
        } else {
            Err(ConfigError::RoutePrefix)
        };
    };
    let is_segment = !segment.is_empty()
        && segment.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        });
    if !is_segment {
        return Err(ConfigError::RoutePrefix);
    }

    Ok(())
}

fn require_non_empty(field: &'static str, value: &str) -> Result<(), ConfigError> {
    if value.trim().is_empty() {
        return Err(ConfigError::Empty(field));
    }

    Ok(())
}

fn parse_install_tenant(tenant_id: &str) -> Result<Option<Uuid>, ConfigError> {
    if tenant_id.is_empty() {
        return Ok(None);
    }
    match Uuid::parse_str(tenant_id) {
        Ok(tenant) if !tenant.is_nil() => Ok(Some(tenant)),
        Ok(_) | Err(_) => Err(ConfigError::InstallTenant),
    }
}

fn validate_service_credential(endpoint: &str, key_path: &str) -> Result<(), ConfigError> {
    if endpoint.is_empty() != key_path.is_empty() {
        return Err(ConfigError::IncompleteServiceCredential);
    }
    Ok(())
}

fn validate_mcp(mcp: &McpConfig) -> Result<(), ConfigError> {
    if !mcp.enabled {
        return Ok(());
    }

    require_non_empty("mcp.public_url", &mcp.public_url)?;
    mcp.bind_addr
        .parse::<std::net::SocketAddr>()
        .map_err(|_| ConfigError::McpBindAddr)?;

    Ok(())
}

fn validate_scoring_nightly(
    mut nightly: ScoringNightlyConfig,
    alerts: &AlertsConfig,
) -> Result<ScoringNightlyConfig, ConfigError> {
    if nightly.redis_url.expose_secret().is_empty() {
        if alerts.enabled {
            nightly.redis_url.clone_from(&alerts.redis_url);
        }
    } else {
        nightly.redis_url = redis_url_with_password(
            "scoring_nightly",
            nightly.redis_url.expose_secret(),
            nightly.redis_password.take(),
        )?;
    }

    if !nightly.enabled {
        return Ok(nightly);
    }

    if nightly.attempts == 0 || nightly.lock_secs == 0 || nightly.backoff_secs == 0 {
        return Err(ConfigError::ScoringNightly(
            "scoring_nightly attempts, lock_secs and backoff_secs must be positive".to_owned(),
        ));
    }

    let now = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or_default();
    match bullmq::job_scheduler::next_cron_millis(&nightly.pattern, now, None, None) {
        Ok(Some(_)) => Ok(nightly),
        Ok(None) => Err(ConfigError::ScoringNightly(format!(
            "scoring_nightly.pattern {:?} never fires",
            nightly.pattern
        ))),
        Err(error) => Err(ConfigError::ScoringNightly(format!(
            "scoring_nightly.pattern {:?} is not a cron pattern: {error}",
            nightly.pattern
        ))),
    }
}

fn validate_scoring(scoring: ScoringConfig) -> Result<ScoringConfig, ConfigError> {
    if scoring.runs_kept == 0 {
        return Err(ConfigError::ScoringRunsKept);
    }
    if !(1..=crate::domain::scoring::MAX_WINDOW_DAYS).contains(&scoring.window_days) {
        return Err(ConfigError::ScoringWindowDays);
    }

    Ok(scoring)
}

fn validate_alerts(mut alerts: AlertsConfig) -> Result<AlertsConfig, ConfigError> {
    if !alerts.enabled {
        return Ok(alerts);
    }

    require_non_empty("alerts.redis_url", alerts.redis_url.expose_secret())?;
    alerts.redis_url = redis_url_with_password(
        "alerts",
        alerts.redis_url.expose_secret(),
        alerts.redis_password.take(),
    )?;
    if alerts.min_interval_secs == 0 || alerts.min_interval_secs > alerts.max_interval_secs {
        return Err(ConfigError::AlertIntervals);
    }
    if alerts.max_rules == 0 || alerts.evaluation_concurrency == 0 {
        return Err(ConfigError::AlertCapacity);
    }
    if alerts.evaluation_lock_secs == 0 || alerts.notifications_kept_per_rule == 0 {
        return Err(ConfigError::AlertCapacity);
    }
    if alerts.delivery_attempts == 0
        || alerts.delivery_backoff_secs == 0
        || alerts.delivery_timeout_secs == 0
        || alerts.delivery_concurrency == 0
    {
        return Err(ConfigError::AlertCapacity);
    }
    for (name, destination) in &alerts.destinations {
        if !is_destination_name(name) {
            return Err(ConfigError::AlertDestinationName(name.clone()));
        }
        destination.check(name)?;
    }
    if alerts.destinations.is_empty() {
        tracing::warn!(
            "alerts are enabled with no destinations: no rule can be created until alerts.destinations names one"
        );
    }

    Ok(alerts)
}

fn redis_url_with_password(
    setting: &'static str,
    url: &str,
    password: Option<SecretString>,
) -> Result<SecretString, ConfigError> {
    let Some(password) = password.filter(|password| !password.expose_secret().is_empty()) else {
        return Ok(SecretString::from(url));
    };

    let mut parsed = url::Url::parse(url).map_err(|_| ConfigError::RedisUrl(setting))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ConfigError::RedisCredentialsTwice(setting));
    }
    // WORKAROUND: `set_password` encodes every reserved byte but `%` (the
    // WHATWG userinfo set keeps it), while the client decodes every `%XX`.
    let escaped = password.expose_secret().replace('%', "%25");
    parsed
        .set_password(Some(&escaped))
        .map_err(|()| ConfigError::RedisUrl(setting))?;

    Ok(SecretString::from(String::from(parsed)))
}

/// Lowercase, because every environment key is lowercased before this
/// configuration is read, and a name written otherwise would be served under a
/// spelling nobody configured.
fn is_destination_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_DESTINATION_NAME_CHARS
        && name.chars().all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || character == '_'
                || character == '-'
        })
}

#[derive(Debug)]
struct Credentials {
    user: String,
    password: SecretString,
}

impl Credentials {
    fn parse(
        user: Option<String>,
        password: Option<SecretString>,
        missing: ConfigError,
    ) -> Result<Self, ConfigError> {
        let user = user.filter(|user| !user.trim().is_empty());
        let password = password.filter(|password| !password.expose_secret().trim().is_empty());
        let (Some(user), Some(password)) = (user, password) else {
            return Err(missing);
        };

        Ok(Self { user, password })
    }
}

#[derive(Debug, Error)]
pub(crate) enum ConfigError {
    #[error("gears.insight-v3-core.config.{0} must not be empty")]
    Empty(&'static str),
    #[error(
        "gears.insight-v3-core.config.route_prefix must be empty or one path segment such as /v3"
    )]
    RoutePrefix,
    #[error(
        "gears.insight-v3-core.config.route_prefix must be set when the gear runs beside another gear"
    )]
    RoutePrefixRequired,
    #[error(
        "clickhouse_user and clickhouse_password are required. The service writes datasets only as this user"
    )]
    MissingCredentials,
    #[error(
        "clickhouse_query_user and clickhouse_query_password are required. The service runs metric queries only as this reader"
    )]
    MissingQueryCredentials,
    #[error("service_token_endpoint and service_private_key_path must both be set or both empty")]
    IncompleteServiceCredential,
    #[error("gears.insight-v3-core.config.tenant_id must be empty or a UUID that is not nil")]
    InstallTenant,
    #[error(
        "gears.insight-v3-core.config.tenant_id is required when MCP is on. MCP works in the install tenant"
    )]
    NoTenantForWork,
    #[error(
        "gears.insight-v3-core.config.scoring_nightly.tenants is required when the nightly scoring job is on. List every tenant of the install, comma-separated"
    )]
    NoScoringTenants,
    #[error(
        "gears.insight-v3-core.config.scoring_nightly.tenants must be UUIDs that are not nil, comma-separated"
    )]
    ScoringTenant,
    #[error("gears.insight-v3-core.config.mcp.bind_addr is not a socket address")]
    McpBindAddr,
    #[error("gears.insight-v3-core.config.dataset_preview_rows must be 1 to {0}")]
    PreviewRows(u64),
    #[error("gears.insight-v3-core.config.dataset_lease_secs must be 1 to {0}")]
    LeaseSecs(i64),
    #[error("gears.insight-v3-core.config.datasets_database must be letters, digits or underscore")]
    DatasetsDatabaseName,
    #[error("gears.insight-v3-core.config.datasets_database must not be the clickhouse_database")]
    DatasetsDatabaseIsTheWarehouse,
    #[error("gears.insight-v3-core.config.alerts.min_interval_secs must be 1 to max_interval_secs")]
    AlertIntervals,
    #[error("gears.insight-v3-core.config.scoring.runs_kept must be positive")]
    ScoringRunsKept,
    #[error("gears.insight-v3-core.config.scoring.window_days must be 1 to 365")]
    ScoringWindowDays,
    #[error("gears.insight-v3-core.config.alerts capacity settings must be positive")]
    AlertCapacity,
    #[error(
        "gears.insight-v3-core.config.alerts.destinations.{0} must be a lowercase name of letters, digits, _ or -"
    )]
    AlertDestinationName(String),
    #[error(
        "gears.insight-v3-core.config.{0}.redis_url must be a URL with a host to carry redis_password"
    )]
    RedisUrl(&'static str),
    #[error(
        "gears.insight-v3-core.config.{0}.redis_url already carries credentials; set them there or in redis_password, not both"
    )]
    RedisCredentialsTwice(&'static str),
    #[error(
        "gears.insight-v3-core.config.alerts.destinations.{name}.{field} is missing or not usable"
    )]
    AlertDestinationField { name: String, field: &'static str },
    #[error("gears.insight-v3-core.config.{0}")]
    ScoringNightly(String),
    #[error("gears.insight-v3-core.config.external_sources is not usable: {0}")]
    ExternalSources(#[source] ExternalSourceRegistryError),
}

#[derive(Debug, Error)]
pub(crate) enum ConfigLoadError {
    #[error("missing gears.insight-v3-core.config section")]
    MissingSection,
    #[error("invalid gears.insight-v3-core.config: {0}")]
    Decode(#[from] serde_json::Error),
    #[error("invalid gears.insight-v3-core.config: {0}")]
    Invalid(#[source] ConfigError),
}

#[cfg(test)]
mod tests;
