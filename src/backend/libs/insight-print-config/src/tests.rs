use serde_json::{Map, Value, json};

use super::redacted_yaml;

type R = Result<(), Box<dyn std::error::Error>>;

const SENTINEL: &str = "sentinel";

fn section(name: &str, value: Value) -> Value {
    json!({ "section": Map::from_iter([(name.to_owned(), value)]) })
}

#[test]
fn a_value_under_a_name_ending_like_a_secret_is_redacted() -> R {
    for name in [
        "password",
        "database_password",
        "passwd",
        "client_secret",
        "secrets",
        "token",
        "api_key",
        "api_keys",
        "token_encryption_key",
        "credentials",
        "dsn",
        "Authorization",
        "x-api-key",
        "clientSecret",
        "APP__GEARS__ANALYTICS__CONFIG__API_KEY",
    ] {
        let printed = redacted_yaml(&section(name, json!("sentinel-value")))?;

        assert!(
            !printed.contains(SENTINEL),
            "should redact: {name}\n{printed}"
        );
    }
    Ok(())
}

#[test]
fn everything_under_a_secret_name_is_redacted() -> R {
    for (name, value) in [
        ("token", json!(9_876_543_210_u64)),
        ("api_keys", json!(["sentinel-a", "sentinel-b"])),
        (
            "credentials",
            json!({ "user": "sentinel-user", "rotated": ["sentinel-old"] }),
        ),
    ] {
        let printed = redacted_yaml(&section(name, value))?;

        assert!(
            !printed.contains(SENTINEL) && !printed.contains("9876543210"),
            "should redact the whole value of: {name}\n{printed}"
        );
    }
    Ok(())
}

#[test]
fn a_value_under_any_other_name_prints() -> R {
    for name in [
        "max_output_tokens",
        "service_tokens",
        "token_ttl_seconds",
        "public_keys",
        "public_key_paths",
        "signing_keys_path",
        "key_prefix",
        "clickhouse_user",
    ] {
        let printed = redacted_yaml(&section(name, json!("visible-value")))?;

        assert!(
            printed.contains("visible-value"),
            "should print: {name}\n{printed}"
        );
    }
    Ok(())
}

#[test]
fn an_unset_secret_prints_as_unset() -> R {
    let printed = redacted_yaml(&json!({ "password": null }))?;

    assert_eq!(printed, "password: null\n");
    Ok(())
}

#[test]
fn a_url_carrying_credentials_is_redacted_under_any_name() -> R {
    let printed = redacted_yaml(&json!({
        "database_url": "mysql://insight:sentinel-password@mariadb:3306/analytics",
        "replicas": ["mysql://insight:sentinel-password@replica:3306/analytics"],
        "clickhouse_url": "http://clickhouse:8123",
    }))?;

    assert!(!printed.contains(SENTINEL), "{printed}");
    assert!(printed.contains("http://clickhouse:8123"), "{printed}");
    Ok(())
}

#[test]
fn a_secret_inside_a_json_string_is_redacted() -> R {
    let hosts = json!({
        "tenant-a.example": {
            "issuer_url": "https://idp.example",
            "client_secret": "sentinel-client-secret",
        }
    });

    let printed = redacted_yaml(&json!({ "hosts": hosts.to_string() }))?;

    assert!(!printed.contains(SENTINEL), "{printed}");
    assert!(printed.contains("https://idp.example"), "{printed}");
    Ok(())
}
