use secrecy::SecretString;
use serde_json::json;

use super::*;

const INSTALL_TENANT: &str = "00000000-0000-4000-8000-000000000001";

fn valid_config() -> GearConfig {
    GearConfig {
        enabled: true,
        route_prefix: String::new(),
        dataset_preview_rows: 50,
        dataset_lease_secs: 60,
        clickhouse_url: "http://clickhouse.example.test:8123".to_owned(),
        clickhouse_database: "insight".to_owned(),
        identity_database: "identity".to_owned(),
        datasets_database: "insight_datasets".to_owned(),
        clickhouse_cluster_mode: false,
        clickhouse_cluster_name: String::new(),
        clickhouse_user: Some("writer".to_owned()),
        clickhouse_password: Some(SecretString::from("writer-secret")),
        clickhouse_query_user: Some("reader".to_owned()),
        clickhouse_query_password: Some(SecretString::from("reader-secret")),
        clickhouse_query: insight_clickhouse::QueryBounds::default(),
        anthropic_token: SecretString::from("test-anthropic-token"),
        mcp: McpConfig::default(),
        chat_model: "claude-sonnet-5".to_owned(),
        database_url: SecretString::from(
            "mysql://insight:secret@mariadb.example.test:3306/insight_v3",
        ),
        identity_url: "http://identity-resolution.example.test:8082".to_owned(),
        analytics_url: "http://analytics.example.test:8081".to_owned(),
        service_name: "insight-v3".to_owned(),
        service_token_endpoint: String::new(),
        service_private_key_path: String::new(),
        tenant_id: INSTALL_TENANT.to_owned(),
        alerts: AlertsConfig::default(),
        scoring_nightly: ScoringNightlyConfig::default(),
        scoring: ScoringConfig::default(),
        external_sources: Vec::new(),
    }
}

fn alerts_on() -> AlertsConfig {
    AlertsConfig {
        enabled: true,
        redis_url: SecretString::from("redis://redis.example.test:6379"),
        destinations: std::collections::BTreeMap::from([(
            "ops".to_owned(),
            DestinationConfig::Discord {
                webhook_url: SecretString::from(
                    "https://discord.example.test/api/webhooks/1/alert-webhook-secret",
                ),
            },
        )]),
        ..AlertsConfig::default()
    }
}

#[test]
fn alerts_are_off_by_default_and_need_no_redis_then() {
    let config = valid_config();
    assert!(!config.alerts.enabled);
    assert!(config.validate().is_ok());
}

#[test]
fn enabled_alerts_need_a_redis_and_sane_bounds() {
    let mut config = valid_config();
    config.alerts = AlertsConfig {
        redis_url: SecretString::from(String::new()),
        ..alerts_on()
    };
    assert!(matches!(
        config.validate(),
        Err(ConfigError::Empty("alerts.redis_url"))
    ));

    let cases: Vec<(&str, AlertsConfig)> = vec![
        (
            "min above max",
            AlertsConfig {
                min_interval_secs: 10,
                max_interval_secs: 5,
                ..alerts_on()
            },
        ),
        (
            "zero interval",
            AlertsConfig {
                min_interval_secs: 0,
                ..alerts_on()
            },
        ),
        (
            "no rules allowed",
            AlertsConfig {
                max_rules: 0,
                ..alerts_on()
            },
        ),
        (
            "no concurrency",
            AlertsConfig {
                evaluation_concurrency: 0,
                ..alerts_on()
            },
        ),
        (
            "destination with a space",
            AlertsConfig {
                destinations: std::collections::BTreeMap::from([(
                    "ops team".to_owned(),
                    DestinationConfig::Telegram {
                        bot_token: SecretString::from("token"),
                        chat_id: "1".to_owned(),
                    },
                )]),
                ..alerts_on()
            },
        ),
        (
            "webhook over plain http",
            AlertsConfig {
                destinations: std::collections::BTreeMap::from([(
                    "ops".to_owned(),
                    DestinationConfig::Discord {
                        webhook_url: SecretString::from(
                            "http://discord.example.test/api/webhooks/1/x",
                        ),
                    },
                )]),
                ..alerts_on()
            },
        ),
        (
            "zulip without a topic",
            AlertsConfig {
                destinations: std::collections::BTreeMap::from([(
                    "ops".to_owned(),
                    DestinationConfig::Zulip {
                        site_url: "https://zulip.example.test".to_owned(),
                        bot_email: "bot@example.test".to_owned(),
                        api_key: SecretString::from("key"),
                        stream: "alerts".to_owned(),
                        topic: " ".to_owned(),
                    },
                )]),
                ..alerts_on()
            },
        ),
    ];
    for (case, alerts) in cases {
        let mut config = valid_config();
        config.alerts = alerts;
        assert!(config.validate().is_err(), "should refuse: {case}");
    }

    let mut config = valid_config();
    config.alerts = alerts_on();
    let validated = config
        .validate()
        .unwrap_or_else(|error| panic!("a whole alerts section is accepted: {error}"));
    assert_eq!(
        validated.alerts().destinations().provider_of("ops"),
        Some("discord")
    );
    assert_eq!(validated.alerts().limits().max_rules, 200);
}

#[test]
fn the_redis_url_is_redacted_from_debug_output() {
    let mut config = valid_config();
    config.alerts = AlertsConfig {
        redis_url: SecretString::from("redis://:alert-redis-secret@redis.example.test:6379"),
        redis_password: Some(SecretString::from("alert-redis-password")),
        ..alerts_on()
    };

    let shown = format!("{config:?}");
    assert!(!shown.contains("alert-redis-secret"), "{shown}");
    assert!(!shown.contains("alert-redis-password"), "{shown}");
    assert!(!shown.contains("alert-webhook-secret"), "{shown}");
    assert!(shown.contains("Discord"), "{shown}");
}

#[test]
fn the_delivery_settings_show_in_debug_output() {
    let mut config = valid_config();
    config.alerts = AlertsConfig {
        delivery_attempts: 7,
        delivery_backoff_secs: 11,
        delivery_timeout_secs: 13,
        delivery_concurrency: 3,
        ..alerts_on()
    };

    let shown = format!("{config:?}");
    for setting in [
        "delivery_attempts: 7",
        "delivery_backoff_secs: 11",
        "delivery_timeout_secs: 13",
        "delivery_concurrency: 3",
    ] {
        assert!(shown.contains(setting), "should show {setting}: {shown}");
    }
}

#[test]
fn a_destination_name_is_a_plain_lowercase_identifier() {
    let cases = [
        ("ops", true),
        ("ops-team", true),
        ("ops_team_2", true),
        ("Ops-Team", false),
        ("OPS", false),
        ("ops team", false),
        ("ops.team", false),
        ("", false),
    ];

    for (name, accepted) in cases {
        let mut config = valid_config();
        config.alerts = AlertsConfig {
            destinations: std::collections::BTreeMap::from([(
                name.to_owned(),
                DestinationConfig::Telegram {
                    bot_token: SecretString::from("token"),
                    chat_id: "1".to_owned(),
                },
            )]),
            ..alerts_on()
        };

        let outcome = config.validate();
        assert_eq!(
            outcome.is_ok(),
            accepted,
            "destination {name:?} should be accepted: {accepted}"
        );
        if !accepted {
            assert!(
                matches!(&outcome, Err(ConfigError::AlertDestinationName(refused)) if refused == name),
                "should refuse the name itself: {name:?}"
            );
        }
    }
}

#[test]
fn a_plain_http_destination_is_admitted_on_loopback_only() {
    let cases = [
        ("https://discord.example.test/api/webhooks/1/x", true),
        ("http://localhost:9000/webhook", true),
        ("http://127.0.0.1:9000/webhook", true),
        ("http://[::1]:9000/webhook", true),
        ("http://discord.example.test/api/webhooks/1/x", false),
        ("http://10.0.0.1:9000/webhook", false),
        ("http://[2001:db8::1]:9000/webhook", false),
        ("ftp://localhost/webhook", false),
        ("not a url", false),
    ];

    for (value, accepted) in cases {
        assert_eq!(
            is_https_or_loopback_http_url(value),
            accepted,
            "should accept {value:?}: {accepted}"
        );
    }
}

#[test]
fn a_redis_password_kept_apart_reaches_the_client_whatever_it_contains() {
    use redis::IntoConnectionInfo as _;

    for password in ["plain", "p@ss/w:rd#?%25 x", "pässwörd"] {
        let mut config = valid_config();
        config.alerts = AlertsConfig {
            redis_url: SecretString::from("redis://redis.example.test:6379"),
            redis_password: Some(SecretString::from(password)),
            ..alerts_on()
        };

        let validated = config
            .validate()
            .unwrap_or_else(|error| panic!("should accept {password:?}: {error}"));
        let alerts = validated.alerts();
        let info = alerts
            .redis_url
            .expose_secret()
            .into_connection_info()
            .unwrap_or_else(|error| {
                panic!("the client should read the URL for {password:?}: {error}")
            });

        assert_eq!(
            info.redis_settings().password(),
            Some(password),
            "{password:?}"
        );
        assert!(
            matches!(info.addr(), redis::ConnectionAddr::Tcp(host, 6379) if host == "redis.example.test"),
            "{password:?}: {:?}",
            info.addr()
        );
        assert!(
            alerts.redis_password.is_none(),
            "once validated the password lives in the URL alone"
        );
    }
}

#[test]
fn a_redis_url_without_a_separate_password_passes_through_untouched() {
    let mut config = valid_config();
    config.alerts = AlertsConfig {
        redis_url: SecretString::from("redis://:embedded-secret@redis.example.test:6379/1"),
        redis_password: Some(SecretString::from(String::new())),
        ..alerts_on()
    };

    let validated = config
        .validate()
        .unwrap_or_else(|error| panic!("an embedded password alone is fine: {error}"));

    assert_eq!(
        validated.alerts().redis_url.expose_secret(),
        "redis://:embedded-secret@redis.example.test:6379/1"
    );
}

#[test]
fn a_second_redis_password_or_an_unusable_url_is_refused() {
    let cases = [
        (
            "redis://:embedded@redis.example.test:6379",
            "credentials twice",
        ),
        ("redis://user@redis.example.test:6379", "credentials twice"),
        ("not a url", "unusable url"),
        ("redis.example.test:6379", "unusable url"),
    ];

    for (url, expected) in cases {
        let mut config = valid_config();
        config.alerts = AlertsConfig {
            redis_url: SecretString::from(url),
            redis_password: Some(SecretString::from("apart")),
            ..alerts_on()
        };

        let refusal = config.validate().err();
        let refused_as_expected = match expected {
            "credentials twice" => {
                matches!(refusal, Some(ConfigError::RedisCredentialsTwice("alerts")))
            }
            _ => matches!(refusal, Some(ConfigError::RedisUrl("alerts"))),
        };
        assert!(
            refused_as_expected,
            "should refuse {url:?} as {expected}: {refusal:?}"
        );
    }
}

#[test]
fn alerts_enabled_without_a_destination_are_accepted_with_a_warning() {
    let mut config = valid_config();
    config.alerts = AlertsConfig {
        destinations: std::collections::BTreeMap::new(),
        ..alerts_on()
    };

    let mut accepted = false;
    let logged = insight_log_context::test_support::capture_output(|| {
        accepted = config.validate().is_ok();
    });

    assert!(
        accepted,
        "a section with no destination still validates; compose ships one"
    );
    assert!(logged.contains("no destinations"), "{logged}");
}

#[test]
fn required_values_must_not_be_empty() {
    for field in ["clickhouse_url", "clickhouse_database"] {
        let mut config = valid_config();
        match field {
            "clickhouse_url" => config.clickhouse_url.clear(),
            "clickhouse_database" => config.clickhouse_database.clear(),
            _ => unreachable!(),
        }

        assert!(config.validate().is_err(), "empty {field} must be rejected");
    }
}

#[test]
fn the_datasets_database_is_an_identifier_apart_from_the_warehouse() {
    let cases = [
        ("insight_datasets", true),
        ("ds2", true),
        ("", false),
        ("insight datasets", false),
        ("insight`datasets", false),
        ("insight-datasets", false),
        ("insight", false),
    ];

    for (name, accepted) in cases {
        let mut config = valid_config();
        config.datasets_database = name.to_owned();

        assert_eq!(
            config.validate().is_ok(),
            accepted,
            "datasets_database {name:?} should be accepted: {accepted}"
        );
    }
}

#[test]
fn the_dataset_settings_stay_within_their_bounds() {
    let previews = [(0, false), (1, true), (500, true), (501, false)];
    for (rows, accepted) in previews {
        let mut config = valid_config();
        config.dataset_preview_rows = rows;

        assert_eq!(
            config.validate().is_ok(),
            accepted,
            "dataset_preview_rows {rows} should be accepted: {accepted}"
        );
    }

    let leases = [(0, false), (1, true), (3600, true), (3601, false)];
    for (seconds, accepted) in leases {
        let mut config = valid_config();
        config.dataset_lease_secs = seconds;

        assert_eq!(
            config.validate().is_ok(),
            accepted,
            "dataset_lease_secs {seconds} should be accepted: {accepted}"
        );
    }
}

#[test]
fn a_migration_refuses_the_same_datasets_database_as_a_served_request() {
    let mut config = valid_config();
    config.datasets_database = "insight".to_owned();

    assert!(config.validate_stores().is_err());
}

#[test]
fn chat_model_must_not_be_empty() {
    let mut config = valid_config();
    config.chat_model.clear();

    assert!(config.validate().is_err());
}

#[test]
fn a_stand_without_an_anthropic_token_still_serves_everything_else() {
    let mut config = valid_config();
    config.anthropic_token = SecretString::from(String::new());
    assert!(
        config.validate().is_ok(),
        "the assistant is one endpoint; the rest of the service does not wait on its key"
    );
}

#[test]
fn secrets_are_redacted_from_debug_output() {
    let mut config = valid_config();
    config.clickhouse_password = Some(SecretString::from("database-secret"));

    let rendered = format!("{config:?}");

    assert!(!rendered.contains("test-ingest-token-0123456789abcdef"));
    assert!(!rendered.contains("database-secret"));
    assert!(!rendered.contains("test-anthropic-token"));
}

const INCOMPLETE_CREDENTIALS: [(Option<&str>, Option<&str>); 5] = [
    (None, None),
    (Some(""), Some("")),
    (Some("user"), None),
    (None, Some("secret")),
    (Some("  "), Some("secret")),
];

#[test]
fn the_service_refuses_to_start_without_a_complete_dataset_writer_credential() {
    for (user, password) in INCOMPLETE_CREDENTIALS {
        let mut config = valid_config();
        config.clickhouse_user = user.map(str::to_owned);
        config.clickhouse_password = password.map(SecretString::from);

        assert!(
            matches!(config.validate(), Err(ConfigError::MissingCredentials)),
            "should refuse writer user {user:?} with password set: {}",
            password.is_some()
        );
    }
}

#[test]
fn migrate_refuses_to_run_without_a_complete_dataset_writer_credential() {
    for (user, password) in INCOMPLETE_CREDENTIALS {
        let mut config = valid_config();
        config.clickhouse_user = user.map(str::to_owned);
        config.clickhouse_password = password.map(SecretString::from);

        assert!(
            matches!(
                config.validate_stores(),
                Err(ConfigError::MissingCredentials)
            ),
            "should refuse writer user {user:?} with password set: {}",
            password.is_some()
        );
    }
}

#[test]
fn the_dataset_client_runs_as_the_writer() {
    let validated = valid_config()
        .validate()
        .unwrap_or_else(|error| panic!("config must be valid: {error}"));
    let client = validated.datasets_client();

    assert_eq!(client.config().user.as_deref(), Some("writer"));
    assert_eq!(client.config().password.as_deref(), Some("writer-secret"));
}

#[test]
fn the_query_client_runs_as_the_reader_and_never_as_the_dataset_writer() {
    let validated = valid_config()
        .validate()
        .unwrap_or_else(|error| panic!("config must be valid: {error}"));
    let client = validated.clickhouse_query_client();

    assert_eq!(client.config().user.as_deref(), Some("reader"));
    assert_eq!(client.config().password.as_deref(), Some("reader-secret"));
}

#[test]
fn the_service_refuses_to_start_without_a_complete_reader_credential() {
    for (user, password) in INCOMPLETE_CREDENTIALS {
        let mut config = valid_config();
        config.clickhouse_query_user = user.map(str::to_owned);
        config.clickhouse_query_password = password.map(SecretString::from);

        assert!(
            matches!(config.validate(), Err(ConfigError::MissingQueryCredentials)),
            "should refuse reader user {user:?} with password set: {}",
            password.is_some()
        );
    }
}

#[test]
fn the_configured_query_bounds_reach_every_clickhouse_client() -> Result<(), serde_json::Error> {
    let bounds = serde_json::from_value(json!({
        "timeout_secs": 300,
        "max_threads": 2,
        "max_memory_bytes": 1_073_741_824_u64,
    }))?;
    let mut config = valid_config();
    config.clickhouse_query = bounds;
    let mut stores_config = valid_config();
    stores_config.clickhouse_query = bounds;
    let stores = stores_config
        .validate_stores()
        .unwrap_or_else(|error| panic!("stores must be valid: {error}"));

    let validated = config
        .validate()
        .unwrap_or_else(|error| panic!("config must be valid: {error}"));

    for (name, client) in [
        ("query", validated.clickhouse_query_client()),
        ("datasets", validated.datasets_client()),
        ("stores", stores.clickhouse().clone()),
    ] {
        let bounds = client.config();
        assert_eq!(
            bounds.query_timeout,
            Some(std::time::Duration::from_secs(300)),
            "timeout of the {name} client"
        );
        assert_eq!(
            bounds.query_max_threads,
            Some(2),
            "threads of the {name} client"
        );
        assert_eq!(
            bounds.query_max_memory_bytes,
            Some(1_073_741_824),
            "memory of the {name} client"
        );
    }
    Ok(())
}
fn mcp_on() -> McpConfig {
    mcp(true, "0.0.0.0:8087", "https://insight.example.test")
}

fn mcp(enabled: bool, bind_addr: &str, public_url: &str) -> McpConfig {
    McpConfig {
        enabled,
        bind_addr: bind_addr.to_owned(),
        public_url: public_url.to_owned(),
        jwks_url: String::new(),
        allow_insecure_private_network: false,
    }
}

#[test]
fn the_mcp_server_is_off_and_bound_to_the_documented_port_by_default() {
    let config = McpConfig::default();

    assert!(!config.enabled);
    assert_eq!(config.bind_addr, "0.0.0.0:8087");
    assert!(config.public_url.is_empty());
}

#[test]
fn a_disabled_mcp_server_needs_no_public_url() {
    assert!(validate_mcp(&McpConfig::default()).is_ok());
}

#[test]
fn an_enabled_mcp_server_without_a_public_url_is_refused() {
    let Err(error) = validate_mcp(&mcp(true, "0.0.0.0:8087", "")) else {
        panic!("a server with no origin has no issuer to verify a token against");
    };

    assert!(
        matches!(error, ConfigError::Empty("mcp.public_url")),
        "{error:?}"
    );
}

#[test]
fn an_enabled_mcp_server_with_an_unparseable_bind_address_is_refused() {
    let Err(error) = validate_mcp(&mcp(
        true,
        "not-an-address",
        "https://insight.example.invalid",
    )) else {
        panic!("an address that is not a socket address cannot be bound");
    };

    assert!(matches!(error, ConfigError::McpBindAddr), "{error:?}");
}

#[test]
fn an_enabled_mcp_server_is_accepted_with_an_origin_and_an_address() {
    assert!(
        validate_mcp(&mcp(
            true,
            "0.0.0.0:8087",
            "https://insight.example.invalid"
        ))
        .is_ok()
    );
}

#[test]
fn a_config_whose_mcp_section_is_invalid_is_refused_as_a_whole() {
    let mut raw = valid_config();
    raw.mcp = mcp(true, "0.0.0.0:8087", "");

    let Err(error) = raw.validate() else {
        panic!("an enabled server with no origin makes the whole config invalid");
    };

    assert!(
        matches!(error, ConfigError::Empty("mcp.public_url")),
        "{error:?}"
    );
}

#[test]
fn a_telegram_chat_id_is_read_whether_the_environment_gave_digits_or_text() {
    let cases = [
        (json!(754_770_951), "754770951"),
        (json!(-1_001_234_567_890_i64), "-1001234567890"),
        (json!("754770951"), "754770951"),
        (json!("@insight_alerts"), "@insight_alerts"),
    ];

    for (written, expected) in cases {
        let parsed: DestinationConfig = serde_json::from_value(json!({
            "provider": "telegram",
            "bot_token": "token",
            "chat_id": written,
        }))
        .unwrap_or_else(|error| panic!("should read chat id {written}: {error}"));

        let DestinationConfig::Telegram { chat_id, .. } = parsed else {
            panic!("should be a Telegram destination: {written}");
        };
        assert_eq!(chat_id, expected, "should read chat id: {written}");
    }
}

#[test]
fn a_warehouse_is_standalone_until_the_operator_says_otherwise() {
    let validated = valid_config()
        .validate()
        .unwrap_or_else(|error| panic!("the default config is valid: {error}"));

    assert_eq!(
        validated.datasets_client().config().topology,
        insight_clickhouse::Topology::Standalone
    );
}

#[test]
fn a_clustered_warehouse_carries_its_cluster_into_every_client() {
    let validated = GearConfig {
        clickhouse_cluster_mode: true,
        clickhouse_cluster_name: "insight_cluster".to_owned(),
        ..valid_config()
    }
    .validate()
    .unwrap_or_else(|error| panic!("a named cluster is valid: {error}"));

    for client in [
        validated.clickhouse_query_client(),
        validated.datasets_client(),
    ] {
        assert_eq!(
            client.config().topology,
            insight_clickhouse::Topology::Replicated
        );
    }
}

#[test]
fn a_slack_destination_is_read_from_its_provider_tag() {
    let parsed: DestinationConfig = serde_json::from_value(json!({
        "provider": "slack",
        "bot_token": "xoxb-token",
        "channel": "C0123456789",
    }))
    .unwrap_or_else(|error| panic!("should read a slack destination: {error}"));

    assert_eq!(parsed.provider().as_str(), "slack");
    let DestinationConfig::Slack { bot_token, channel } = parsed else {
        panic!("should be a Slack destination");
    };
    assert_eq!(bot_token.expose_secret(), "xoxb-token");
    assert_eq!(channel, "C0123456789");
}

#[test]
fn a_slack_destination_needs_a_bot_token_and_a_channel() {
    let cases = [
        ("bot_token", " ", "C0123456789"),
        ("channel", "xoxb-token", " "),
    ];

    for (field, bot_token, channel) in cases {
        let mut config = valid_config();
        config.alerts = AlertsConfig {
            destinations: std::collections::BTreeMap::from([(
                "ops".to_owned(),
                DestinationConfig::Slack {
                    bot_token: SecretString::from(bot_token),
                    channel: channel.to_owned(),
                },
            )]),
            ..alerts_on()
        };

        let outcome = config.validate();
        assert!(
            matches!(&outcome, Err(ConfigError::AlertDestinationField { name, field: refused }) if name == "ops" && *refused == field),
            "should refuse a blank {field}"
        );
    }
}

#[test]
fn the_external_sources_are_read_into_the_registry_the_drilldown_links_through()
-> Result<(), Box<dyn std::error::Error>> {
    let config: GearConfig = serde_json::from_value(json!({
        "external_sources": [{
            "id": "source-a",
            "provider": "github",
            "web_base_url": "https://git.example.com"
        }]
    }))?;
    let config = GearConfig {
        external_sources: config.external_sources,
        ..valid_config()
    };

    let validated = config.validate()?;

    let links = validated.external_sources().evidence_links(
        "github",
        "source-a",
        "commit",
        Some("group/app"),
        Some("a1b2c3"),
    );
    assert_eq!(
        links.record.as_deref(),
        Some("https://git.example.com/group/app/commit/a1b2c3")
    );
    Ok(())
}

#[test]
fn an_unusable_external_source_stops_startup() {
    for (id, web_base_url) in [
        ("source-a", "https://git.example.com#fragment"),
        ("source-a", "git.example.com"),
        (" source-a", "https://git.example.com"),
    ] {
        let config = GearConfig {
            external_sources: vec![ExternalSourceConfig {
                id: id.to_owned(),
                provider: insight_external_sources::ExternalSourceProvider::Github,
                web_base_url: web_base_url.to_owned(),
            }],
            ..valid_config()
        };

        assert!(
            matches!(config.validate(), Err(ConfigError::ExternalSources(_))),
            "should refuse: {id:?} at {web_base_url}"
        );
    }
}

#[test]
fn a_partial_service_credential_is_refused_and_a_complete_one_is_kept() {
    let mut partial = valid_config();
    partial.service_token_endpoint =
        "http://authenticator.example.test:8093/internal/token".to_owned();
    assert!(matches!(
        partial.validate(),
        Err(ConfigError::IncompleteServiceCredential)
    ));

    let mut complete = valid_config();
    complete.service_token_endpoint =
        "http://authenticator.example.test:8093/internal/token".to_owned();
    complete.service_private_key_path = "/keys/insight-v3.key.pem".to_owned();
    complete.scoring_nightly.tenants = "00000000-0000-4000-8000-000000000001".to_owned();
    let Ok(validated) = complete.validate() else {
        panic!("a complete credential validates");
    };
    let Some(credential) = validated.service_credential() else {
        panic!("credential is present");
    };
    assert_eq!(credential.name, "insight-v3");
    let Ok(absent) = valid_config().validate() else {
        panic!("an empty credential validates");
    };
    assert!(absent.service_credential().is_none());
}

#[test]
fn a_service_credential_needs_no_install_tenant() {
    let mut keyed = keyed_for_nightly();
    keyed.tenant_id = String::new();
    keyed.scoring_nightly.tenants = "00000000-0000-4000-8000-000000000001".to_owned();

    assert!(keyed.validate().is_ok());
}

fn keyed_for_nightly() -> GearConfig {
    let mut keyed = valid_config();
    keyed.service_token_endpoint =
        "http://authenticator.example.test:8093/internal/token".to_owned();
    keyed.service_private_key_path = "/keys/insight-v3.key.pem".to_owned();
    keyed.alerts = alerts_on();
    keyed
}

#[test]
fn the_nightly_job_without_tenants_to_score_is_refused() {
    let keyed = keyed_for_nightly();

    assert!(matches!(
        keyed.validate(),
        Err(ConfigError::NoScoringTenants)
    ));
}

#[test]
fn no_tenant_list_is_needed_when_the_nightly_job_cannot_run() {
    let mut off = keyed_for_nightly();
    off.scoring_nightly.enabled = false;
    let mut keyless = keyed_for_nightly();
    keyless.service_token_endpoint = String::new();
    keyless.service_private_key_path = String::new();
    let mut no_redis = keyed_for_nightly();
    no_redis.alerts = AlertsConfig::default();

    for (case, config) in [("off", off), ("keyless", keyless), ("no redis", no_redis)] {
        assert!(config.validate().is_ok(), "should validate: {case}");
    }
}

#[test]
fn the_nightly_tenants_are_kept_once_each_in_order() -> Result<(), ConfigError> {
    let first = "00000000-0000-4000-8000-000000000001";
    let second = "00000000-0000-4000-8000-000000000002";
    let mut keyed = keyed_for_nightly();
    keyed.scoring_nightly.tenants = format!(" {first},{second} ,{first},");

    let validated = keyed.validate()?;

    let kept: Vec<String> = validated
        .scoring_tenants()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(kept, [first, second]);
    Ok(())
}

#[test]
fn a_nightly_tenant_that_is_not_a_usable_uuid_is_refused() {
    for tenant in ["not-a-uuid", "00000000-0000-0000-0000-000000000000"] {
        let mut config = valid_config();
        config.scoring_nightly.tenants = tenant.to_owned();
        assert!(
            matches!(config.validate(), Err(ConfigError::ScoringTenant)),
            "should refuse: {tenant:?}"
        );
    }
}

#[test]
fn the_install_tenant_is_kept_without_a_service_credential() {
    let tenant = "00000000-0000-4000-8000-000000000001";
    let mut alone = valid_config();
    alone.tenant_id = tenant.to_owned();
    let Ok(validated) = alone.validate() else {
        panic!("an install tenant alone validates");
    };
    assert!(validated.service_credential().is_none());

    let mut stores = valid_config();
    stores.tenant_id = tenant.to_owned();
    let Ok(store) = stores.validate_stores() else {
        panic!("the stores validate with an install tenant");
    };
    assert_eq!(
        store.install_tenant().map(|id| id.to_string()),
        Some(tenant.to_owned())
    );
}

#[test]
fn mcp_without_the_install_tenant_is_refused_and_alerts_need_none() {
    let mut mcp = valid_config();
    mcp.tenant_id = String::new();
    mcp.mcp = mcp_on();
    let mut alerts = valid_config();
    alerts.tenant_id = String::new();
    alerts.alerts = alerts_on();

    assert!(matches!(mcp.validate(), Err(ConfigError::NoTenantForWork)));
    assert!(
        alerts.validate().is_ok(),
        "alerts run as each rule's tenant"
    );
}

#[test]
fn an_empty_tenant_id_means_no_install_tenant() {
    let mut config = valid_config();
    config.tenant_id = String::new();
    let Ok(store) = config.validate_stores() else {
        panic!("the stores validate without an install tenant");
    };
    assert!(store.install_tenant().is_none());
}

#[test]
fn a_tenant_id_that_is_not_a_usable_uuid_is_refused() {
    for tenant in ["not-a-uuid", "00000000-0000-0000-0000-000000000000", " "] {
        let mut config = valid_config();
        config.tenant_id = tenant.to_owned();
        assert!(
            matches!(config.validate(), Err(ConfigError::InstallTenant)),
            "should refuse: {tenant:?}"
        );

        let mut stores = valid_config();
        stores.tenant_id = tenant.to_owned();
        assert!(
            matches!(stores.validate_stores(), Err(ConfigError::InstallTenant)),
            "the stores should refuse: {tenant:?}"
        );
    }
}

#[test]
fn the_nightly_job_defaults_to_03_00_utc() {
    let validated = valid_config()
        .validate()
        .unwrap_or_else(|error| panic!("the default config is valid: {error}"));

    assert!(validated.scoring_nightly().enabled);
    assert_eq!(validated.scoring_nightly().pattern, "0 3 * * *");
}

#[test]
fn scoring_keeps_ninety_runs_by_default() {
    let validated = valid_config()
        .validate()
        .unwrap_or_else(|error| panic!("the default config is valid: {error}"));

    assert_eq!(validated.scoring().runs_kept, 90);
}

#[test]
fn scoring_that_keeps_no_runs_is_refused() {
    let mut config = valid_config();
    config.scoring.runs_kept = 0;

    let Err(error) = config.validate() else {
        panic!("a run limit of zero should be refused");
    };

    assert!(error.to_string().contains("scoring.runs_kept"), "{error}");
}

#[test]
fn scoring_window_is_ninety_days_by_default() {
    let validated = valid_config()
        .validate()
        .unwrap_or_else(|error| panic!("the default config is valid: {error}"));

    assert_eq!(validated.scoring().window_days, 90);
}

#[test]
fn a_scoring_window_of_zero_or_over_a_year_is_refused() {
    for days in [0, 366] {
        let mut config = valid_config();
        config.scoring.window_days = days;

        let Err(error) = config.validate() else {
            panic!("a window of {days} days should be refused");
        };

        assert!(error.to_string().contains("scoring.window_days"), "{error}");
    }
}

#[test]
fn a_scoring_window_of_a_year_is_accepted() {
    let mut config = valid_config();
    config.scoring.window_days = 365;

    let validated = config
        .validate()
        .unwrap_or_else(|error| panic!("365 days is valid: {error}"));

    assert_eq!(validated.scoring().window_days, 365);
}

#[test]
fn a_nightly_pattern_that_is_not_cron_is_refused() {
    let mut config = valid_config();
    config.scoring_nightly.pattern = "every night".to_owned();

    let Err(error) = config.validate() else {
        panic!("a pattern that is not cron should be refused");
    };

    assert!(
        error.to_string().contains("scoring_nightly.pattern"),
        "{error}"
    );
}

#[test]
fn a_nightly_job_with_zero_attempts_lock_or_backoff_is_refused() {
    for (attempts, lock_secs, backoff_secs) in [(0, 1800, 600), (3, 0, 600), (3, 1800, 0)] {
        let mut config = valid_config();
        config.scoring_nightly.attempts = attempts;
        config.scoring_nightly.lock_secs = lock_secs;
        config.scoring_nightly.backoff_secs = backoff_secs;

        let Err(error) = config.validate() else {
            panic!(
                "{attempts} attempts, {lock_secs}s lock, {backoff_secs}s backoff should be refused"
            );
        };

        assert!(error.to_string().contains("scoring_nightly"), "{error}");
    }
}

#[test]
fn a_disabled_nightly_job_skips_the_pattern_check() {
    let mut config = valid_config();
    config.scoring_nightly.enabled = false;
    config.scoring_nightly.pattern = "every night".to_owned();

    assert!(config.validate().is_ok());
}

#[test]
fn the_nightly_job_keeps_its_redis_with_alerts_off() {
    let mut config = valid_config();
    config.alerts.enabled = false;
    config.scoring_nightly.redis_url = SecretString::from("redis://redis.example.test:6379");

    let validated = config
        .validate()
        .unwrap_or_else(|error| panic!("a nightly Redis without alerts is valid: {error}"));

    assert_eq!(
        validated.scoring_nightly().redis_url.expose_secret(),
        "redis://redis.example.test:6379"
    );
}

#[test]
fn the_nightly_redis_url_is_redacted_from_debug_output() {
    let mut config = valid_config();
    config.scoring_nightly.redis_url =
        SecretString::from("redis://:nightly-secret@redis.example.test:6379");
    config.scoring_nightly.redis_password = Some(SecretString::from("nightly-password"));

    assert!(!format!("{config:?}").contains("nightly-secret"));
    assert!(!format!("{config:?}").contains("nightly-password"));

    config.scoring_nightly.redis_password = None;

    let validated = config
        .validate()
        .unwrap_or_else(|error| panic!("the config is valid: {error}"));

    assert!(!format!("{validated:?}").contains("nightly-secret"));
}

#[test]
fn a_nightly_redis_password_kept_apart_reaches_the_client_whatever_it_contains() {
    use redis::IntoConnectionInfo as _;

    let password = "p@ss/w:rd#?%25 x";
    let mut config = valid_config();
    config.scoring_nightly.redis_url = SecretString::from("redis://redis.example.test:6379");
    config.scoring_nightly.redis_password = Some(SecretString::from(password));

    let validated = config
        .validate()
        .unwrap_or_else(|error| panic!("should accept {password:?}: {error}"));
    let nightly = validated.scoring_nightly();
    let info = nightly
        .redis_url
        .expose_secret()
        .into_connection_info()
        .unwrap_or_else(|error| panic!("the client should read the URL: {error}"));

    assert_eq!(info.redis_settings().password(), Some(password));
    assert!(nightly.redis_password.is_none());
}

#[test]
fn a_nightly_redis_url_that_cannot_carry_the_password_is_refused() {
    let mut twice = valid_config();
    twice.scoring_nightly.redis_url =
        SecretString::from("redis://:embedded@redis.example.test:6379");
    twice.scoring_nightly.redis_password = Some(SecretString::from("apart"));

    let refusal = twice.validate().err();
    assert!(
        matches!(
            refusal,
            Some(ConfigError::RedisCredentialsTwice("scoring_nightly"))
        ),
        "{refusal:?}"
    );

    let mut unusable = valid_config();
    unusable.scoring_nightly.redis_url = SecretString::from("not a url");
    unusable.scoring_nightly.redis_password = Some(SecretString::from("apart"));

    let Err(error) = unusable.validate() else {
        panic!("a nightly Redis URL without a host should be refused");
    };
    assert!(
        matches!(error, ConfigError::RedisUrl("scoring_nightly")),
        "{error:?}"
    );
    assert!(
        error.to_string().contains("scoring_nightly.redis_url"),
        "{error}"
    );
}

#[test]
fn the_nightly_job_without_its_own_redis_uses_the_alerts_redis() {
    let mut config = valid_config();
    config.alerts = AlertsConfig {
        redis_password: Some(SecretString::from("alert-redis-password")),
        ..alerts_on()
    };

    let validated = config
        .validate()
        .unwrap_or_else(|error| panic!("the config is valid: {error}"));

    assert!(!validated.alerts().redis_url.expose_secret().is_empty());
    assert_eq!(
        validated.scoring_nightly().redis_url.expose_secret(),
        validated.alerts().redis_url.expose_secret()
    );
}

#[test]
fn the_nightly_job_prefers_its_own_redis_over_the_alerts_redis() {
    let mut config = valid_config();
    config.alerts = alerts_on();
    config.scoring_nightly.redis_url = SecretString::from("redis://nightly.example.test:6379");

    let validated = config
        .validate()
        .unwrap_or_else(|error| panic!("the config is valid: {error}"));

    assert_eq!(
        validated.scoring_nightly().redis_url.expose_secret(),
        "redis://nightly.example.test:6379"
    );
}

#[test]
fn the_nightly_job_has_no_redis_when_alerts_are_off_and_none_is_set() {
    let validated = valid_config()
        .validate()
        .unwrap_or_else(|error| panic!("the default config is valid: {error}"));

    assert!(
        validated
            .scoring_nightly()
            .redis_url
            .expose_secret()
            .is_empty()
    );
}

#[test]
fn a_disabled_nightly_job_keeps_a_redis_it_can_remove_its_schedule_from() {
    use redis::IntoConnectionInfo as _;

    let mut config = valid_config();
    config.scoring_nightly.enabled = false;
    config.scoring_nightly.redis_url = SecretString::from("redis://redis.example.test:6379");
    config.scoring_nightly.redis_password = Some(SecretString::from("apart"));

    let validated = config
        .validate()
        .unwrap_or_else(|error| panic!("the config is valid: {error}"));
    let info = validated
        .scoring_nightly()
        .redis_url
        .expose_secret()
        .into_connection_info()
        .unwrap_or_else(|error| panic!("the client should read the URL: {error}"));

    assert_eq!(info.redis_settings().password(), Some("apart"));
}

fn decide(section: Option<&serde_json::Value>, host: Host) -> Result<Decision, ConfigLoadError> {
    GearConfig::decide(section, host)
}

#[test]
fn the_section_decides_on_off_or_error_per_host() {
    let cases = [
        (Host::Standalone, None, "error"),
        (Host::SecondGear, None, "off"),
        (Host::Standalone, Some(json!({ "enabled": false })), "off"),
        (Host::SecondGear, Some(json!({ "enabled": false })), "off"),
        (Host::Standalone, Some(json!({})), "on"),
        (
            Host::SecondGear,
            Some(json!({ "route_prefix": "/v3" })),
            "on",
        ),
        (Host::SecondGear, Some(json!({})), "error"),
        (
            Host::SecondGear,
            Some(json!({ "route_prefix": "" })),
            "error",
        ),
    ];

    for (host, section, expected) in cases {
        let outcome = match decide(section.as_ref(), host) {
            Ok(Decision::On(_)) => "on",
            Ok(Decision::Off) => "off",
            Err(_) => "error",
        };
        assert_eq!(outcome, expected, "{host:?} with {section:?}");
    }
}

#[test]
fn a_second_gear_without_a_prefix_is_refused_by_name() {
    let refused = decide(Some(&json!({})), Host::SecondGear);

    assert!(
        matches!(
            refused,
            Err(ConfigLoadError::Invalid(ConfigError::RoutePrefixRequired))
        ),
        "got {refused:?}"
    );
}

#[test]
fn the_route_prefix_is_empty_or_one_path_segment() {
    for good in ["", "/v3", "/insight_v3", "/v-3"] {
        let mut config = valid_config();
        config.route_prefix = good.to_owned();
        let validated = config
            .validate()
            .unwrap_or_else(|error| panic!("{good:?} should be accepted: {error}"));
        assert_eq!(validated.route_prefix(), good);
    }
    for bad in ["/", "v3", "/v3/", "/v3/api", "/v 3", "/{id}"] {
        let mut config = valid_config();
        config.route_prefix = bad.to_owned();
        assert!(
            matches!(config.validate(), Err(ConfigError::RoutePrefix)),
            "{bad:?} should be refused"
        );
    }
}
