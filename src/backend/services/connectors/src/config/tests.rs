use super::*;

type R = Result<(), Box<dyn std::error::Error>>;

fn app(config: serde_json::Value) -> AppConfig {
    let mut app = AppConfig::default();
    app.gears.insert(
        "connectors".to_owned(),
        serde_json::Value::Object(serde_json::Map::from_iter([("config".to_owned(), config)])),
    );
    app
}

fn valid_config() -> serde_json::Value {
    serde_json::json!({
        "database_url": "mysql://user:password@localhost/connectors",
        "clickhouse_url": "http://localhost:8123",
        "identity_url": "http://localhost:8082"
    })
}

#[test]
fn check_requires_the_connectors_config_section() -> R {
    let error = crate::gear::check_config(&AppConfig::default())
        .err()
        .ok_or("expected invalid configuration")?;
    assert!(
        error
            .to_string()
            .contains("missing `gears.connectors.config`")
    );
    Ok(())
}

#[test]
fn check_names_the_invalid_leaf_and_its_environment_override() -> R {
    for (key, value) in [
        ("database_url", "https://localhost/connectors"),
        ("database_url", "mysql://localhost"),
        ("clickhouse_url", ""),
        ("clickhouse_url", "file:///tmp/example"),
        ("clickhouse_database", " "),
        ("identity_url", ""),
        ("identity_url", "file:///tmp/example"),
    ] {
        let mut config = valid_config();
        config[key] = serde_json::json!(value);
        let error = crate::gear::check_config(&app(config))
            .err()
            .ok_or("expected invalid configuration")?
            .to_string();
        assert!(
            error.contains(&format!("APP__gears__connectors__config__{key}")),
            "should reject {key}={value:?}: {error}"
        );
    }
    Ok(())
}

#[test]
fn check_accepts_a_database_url_or_database_leaves() -> R {
    crate::gear::check_config(&app(valid_config()))?;
    let mut config = valid_config();
    config
        .as_object_mut()
        .ok_or("missing config")?
        .remove("database_url");
    config["database_host"] = serde_json::json!("localhost");
    config["database_user"] = serde_json::json!("user");
    crate::gear::check_config(&app(config))?;
    Ok(())
}

#[test]
fn database_leaves_are_required_without_a_url() -> R {
    for (key, value) in [
        ("database_host", serde_json::json!("")),
        ("database_user", serde_json::json!("")),
        ("database_name", serde_json::json!("")),
        ("database_port", serde_json::json!(0)),
    ] {
        let mut raw = serde_json::json!({"database_host": "localhost", "database_user": "user"});
        raw[key] = value;
        let config: GearConfig = serde_json::from_value(raw)?;
        let error = config
            .database_url()
            .err()
            .ok_or("expected invalid configuration")?
            .to_string();
        assert!(error.contains(key), "should reject {key}: {error}");
    }
    Ok(())
}

#[test]
fn database_credentials_cannot_change_url_structure() -> R {
    let config = GearConfig {
        database_host: "localhost".to_owned(),
        database_user: "user@host".to_owned(),
        database_name: "example/name".to_owned(),
        database_password: SecretString::from("p@ss:/?#%2F word"),
        ..GearConfig::default()
    };
    let url = config.database_url()?;
    let parsed = Url::parse(url.expose_secret())?;
    assert_eq!(parsed.host_str(), Some("localhost"));
    assert_eq!(parsed.username(), "user%40host");
    assert_eq!(parsed.password(), Some("p%40ss%3A%2F%3F%23%252F%20word"));
    assert_eq!(parsed.path(), "/example%2Fname");
    assert!(parsed.query().is_none());
    assert!(parsed.fragment().is_none());
    Ok(())
}

#[test]
fn explicit_url_takes_precedence_over_database_leaves() -> R {
    let config: GearConfig = serde_json::from_value(valid_config())?;
    assert_eq!(
        config.database_url()?.expose_secret(),
        "mysql://user:password@localhost/connectors"
    );
    Ok(())
}

#[test]
fn printed_configuration_hides_every_secret_field() -> R {
    let raw = serde_json::json!({
        "database_url": "mysql://user:sentinel-database-url@localhost/connectors",
        "database_password": "sentinel-database-password",
        "clickhouse_password": "sentinel-clickhouse-password",
        "database_host": "localhost"
    });
    let typed: GearConfig = serde_json::from_value(raw.clone())?;
    let secret_fields = [
        typed.database_url.expose_secret(),
        typed.database_password.expose_secret(),
        typed.clickhouse_password.expose_secret(),
    ];
    assert!(
        secret_fields.iter().all(|field| field.contains("sentinel")),
        "the fixture should fill every secret field: {secret_fields:?}"
    );

    let printed = insight_print_config::redacted_yaml(&app(raw))?;

    assert!(
        !printed.contains("sentinel"),
        "a secret printed in clear:\n{printed}"
    );
    assert!(printed.contains("localhost"), "{printed}");
    Ok(())
}

#[test]
fn malformed_config_errors_never_echo_secrets() -> R {
    let error = crate::gear::check_config(&app(serde_json::json!({
        "database_port": "example-secret"
    })))
    .err()
    .ok_or("expected invalid configuration")?
    .to_string();
    assert!(!error.contains("example-secret"));
    assert!(error.contains("invalid `gears.connectors.config`"));
    Ok(())
}

#[test]
fn cluster_configuration_requires_identity() {
    let identified = || {
        let mut raw = valid_config();
        raw["cluster"] = serde_json::json!({"enabled": true});
        raw["namespace"] = serde_json::json!("example");
        raw["tenant_id"] = serde_json::json!("tenant01");
        raw
    };
    assert!(
        crate::gear::check_config(&app(identified())).is_ok(),
        "should accept a cluster with its identity"
    );

    for (key, value) in [
        ("namespace", serde_json::json!("")),
        ("tenant_id", serde_json::json!("")),
        ("namespace", serde_json::json!("INVALID")),
    ] {
        let mut raw = identified();
        raw[key] = value;
        assert!(
            crate::gear::check_config(&app(raw)).is_err(),
            "should reject {key}"
        );
    }
}

#[test]
fn the_connector_secrets_namespace_is_a_cluster_identifier_or_empty() -> R {
    for (namespace, accepted) in [
        ("", true),
        ("example-connector-secrets", true),
        ("Example_Secrets", false),
        ("example/secrets", false),
    ] {
        let mut raw = valid_config();
        raw["cluster"] = serde_json::json!({"enabled": true});
        raw["namespace"] = serde_json::json!("example");
        raw["tenant_id"] = serde_json::json!("tenant01");
        raw["connector_secrets_namespace"] = serde_json::json!(namespace);

        let result = crate::gear::check_config(&app(raw));

        match (result, accepted) {
            (Ok(()), true) => {}
            (Err(error), false) => assert!(
                error
                    .to_string()
                    .contains("APP__gears__connectors__config__connector_secrets_namespace"),
                "{error}"
            ),
            (result, _) => return Err(format!("{namespace:?}: {result:?}").into()),
        }
    }
    Ok(())
}

#[test]
fn the_audit_section_of_the_chart_loads_and_an_absent_one_keeps_the_producer_off() -> R {
    let absent = extract_gear_config(&app(valid_config()))?;
    assert!(absent.audit.brokers.is_empty());

    let mut config = valid_config();
    config["audit"] = serde_json::json!({
        "brokers": "redpanda.example:9092",
        "retention_ms": 0,
        "replication_factor": 3
    });
    let rendered = extract_gear_config(&app(config.clone()))?;
    assert_eq!(rendered.audit.brokers, "redpanda.example:9092");
    assert_eq!(rendered.audit.replication_factor, 3);

    config["audit"]["unknown"] = serde_json::json!(true);
    assert!(extract_gear_config(&app(config)).is_err());
    Ok(())
}

#[test]
fn the_mock_connector_stays_hidden_unless_the_config_turns_it_on() -> R {
    for (flag, shown) in [(None, false), (Some(false), false), (Some(true), true)] {
        let mut config = valid_config();
        if let Some(flag) = flag {
            config["show_mock_connector"] = serde_json::json!(flag);
        }

        let gear = extract_gear_config(&app(config))?;

        assert_eq!(
            gear.show_mock_connector, shown,
            "show_mock_connector={flag:?}"
        );
    }
    Ok(())
}
