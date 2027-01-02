use serde::Serialize;
use serde_json::Value;

const REDACTED: &str = "<redacted>";

const SECRET_NAME_ENDINGS: [&str; 12] = [
    "password",
    "passwords",
    "passwd",
    "secret",
    "secrets",
    "token",
    "key",
    "keys",
    "credential",
    "credentials",
    "dsn",
    "authorization",
];

const PUBLIC_KEY_NAME_ENDINGS: [&str; 2] = ["publickey", "publickeys"];

#[derive(Debug, thiserror::Error)]
pub enum PrintConfigError {
    #[error("serializing the configuration: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("rendering the configuration as YAML: {0}")]
    Render(#[from] serde_yaml::Error),
}

/// The configuration as YAML, with `<redacted>` in place of everything under a
/// name that ends like a secret, every URL that carries credentials, and every
/// such secret inside a JSON document held in a string.
///
/// # Errors
/// The configuration does not serialize.
pub fn redacted_yaml(config: &impl Serialize) -> Result<String, PrintConfigError> {
    let mut tree = serde_json::to_value(config)?;
    redact("", &mut tree);
    Ok(serde_yaml::to_string(&tree)?)
}

fn redact(name: &str, value: &mut Value) {
    if value.is_null() {
        return;
    }
    if names_a_secret(name) {
        *value = Value::String(REDACTED.to_owned());
        return;
    }

    match value {
        Value::Object(fields) => {
            for (name, field) in fields {
                redact(name, field);
            }
        }
        Value::Array(items) => {
            for item in items {
                redact(name, item);
            }
        }
        Value::String(text) => {
            if carries_url_credentials(text) {
                *value = Value::String(REDACTED.to_owned());
            } else if let Some(mut document) = embedded_json(text) {
                redact("", &mut document);
                *value = Value::String(document.to_string());
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

fn names_a_secret(name: &str) -> bool {
    let name: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let ends_with_any = |endings: &[&str]| endings.iter().any(|ending| name.ends_with(ending));

    ends_with_any(&SECRET_NAME_ENDINGS) && !ends_with_any(&PUBLIC_KEY_NAME_ENDINGS)
}

fn carries_url_credentials(text: &str) -> bool {
    text.split_once("://")
        .is_some_and(|(_, rest)| rest.contains('@'))
}

fn embedded_json(text: &str) -> Option<Value> {
    if !text.trim_start().starts_with(['{', '[']) {
        return None;
    }
    serde_json::from_str(text).ok()
}

#[cfg(test)]
mod tests;
