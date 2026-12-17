use insight_log_context::test_support::{capture_output, capture_probe_output};
use insight_log_context::{CORRELATION_ID_HEADER, LogContextLayer};
use uuid::Uuid;

use crate::config::GearConfig;

type R = Result<(), Box<dyn std::error::Error>>;

const SEEDED_BEARER: &str = "seeded-bearer-3192";
const SEEDED_DB_PASSWORD: &str = "seeded-mariadb-password-3192";
const SEEDED_ANTHROPIC_TOKEN: &str = "seeded-anthropic-token-3192";
const SEEDED_CLICKHOUSE_PASSWORD: &str = "seeded-clickhouse-password-3192";

#[test]
fn a_request_carrying_a_bearer_logs_none_of_it() -> R {
    let output = capture_probe_output(
        LogContextLayer::new(),
        &[
            (CORRELATION_ID_HEADER, "corr-3192"),
            ("authorization", &format!("Bearer {SEEDED_BEARER}")),
        ],
        Some(Uuid::from_u128(7)),
    )?;

    assert!(!output.is_empty(), "the probe request must log something");
    assert!(
        !output.contains(SEEDED_BEARER),
        "leaked: bearer in {output}"
    );

    Ok(())
}

#[test]
fn logging_the_config_renders_markers_rather_than_its_secrets() {
    let config = GearConfig {
        database_url: format!("mysql://insight:{SEEDED_DB_PASSWORD}@mariadb:3306/insight_v3")
            .into(),
        clickhouse_password: Some(SEEDED_CLICKHOUSE_PASSWORD.to_owned().into()),
        anthropic_token: SEEDED_ANTHROPIC_TOKEN.to_owned().into(),
        ..GearConfig::default()
    };

    let output = capture_output(|| tracing::info!(?config, "config loaded"));

    for seeded in [
        SEEDED_DB_PASSWORD,
        SEEDED_CLICKHOUSE_PASSWORD,
        SEEDED_ANTHROPIC_TOKEN,
    ] {
        assert!(!output.contains(seeded), "leaked: {seeded} in {output}");
    }

    assert!(output.contains("config loaded"), "{output}");
    assert!(output.contains("[REDACTED]"), "{output}");
}
