use std::collections::BTreeSet;

use super::*;
use crate::config::TenantSettingsMap;

const TENANT_A: Uuid = Uuid::from_u128(0xaaaa_aaaa_0000_4000_8000_0000_0000_000a);
const TENANT_B: Uuid = Uuid::from_u128(0xbbbb_bbbb_0000_4000_8000_0000_0000_000b);

fn a_on_b_off() -> Result<GearConfig, serde_json::Error> {
    let mut config = stand_key_config();
    config.ai_assist.enabled = false;
    config.metric_catalog.tenant_metrics_enabled = false;
    config.tenant_settings = serde_json::from_value::<TenantSettingsMap>(json!({
        TENANT_A.to_string(): {
            "metric_catalog": { "tenant_metrics_enabled": true },
            "ai_assist": { "enabled": true, "admin_only": false }
        },
        TENANT_B.to_string(): { "ai_assist": { "admin_only": false } }
    }))?;
    Ok(config)
}

async fn tenant_metric_keys(db: &DatabaseConnection, tenant: Uuid) -> TestResult<BTreeSet<String>> {
    let resp = app(db.clone(), tenant, a_on_b_off()?)
        .oneshot(get("/v1/metric-definitions")?)
        .await?;
    assert_eq!(resp.status(), StatusCode::OK, "tenant {tenant}");

    let body = body_json(resp).await?;
    let keys = body["metrics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|metric| metric["entity_type"] == "tenant")
        .filter_map(|metric| metric["metric_key"].as_str().map(str::to_owned))
        .collect();
    Ok(keys)
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn the_ci_catalogue_follows_the_settings_of_the_callers_tenant() -> TestResult {
    let Some(db) = connect_or_skip().await? else {
        return Ok(());
    };
    crate::domain::metric_definitions::reconcile_builtin_definitions(&db).await?;

    let on = tenant_metric_keys(&db, TENANT_A).await?;
    let off = tenant_metric_keys(&db, TENANT_B).await?;

    assert!(
        on.iter().any(|key| key.starts_with("ci.")),
        "tenant A turns tenant metrics on and should see ci.*: {on:?}"
    );
    assert!(
        off.is_empty(),
        "tenant B keeps the install default off: {off:?}"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn ai_assist_answers_only_the_tenant_that_turns_it_on() -> TestResult {
    let Some(db) = connect_or_skip().await? else {
        return Ok(());
    };

    for (tenant, enabled) in [(TENANT_A, true), (TENANT_B, false)] {
        let config = app(db.clone(), tenant, a_on_b_off()?)
            .oneshot(get("/v1/ai/config")?)
            .await?;
        assert_eq!(config.status(), StatusCode::OK);
        assert_eq!(
            body_json(config).await?["enabled"],
            enabled,
            "tenant {tenant}"
        );

        let explain = app(db.clone(), tenant, a_on_b_off()?)
            .oneshot(json_req("POST", "/v1/ai/explain", &explain::snapshot())?)
            .await?;
        if enabled {
            assert_ne!(
                explain.status(),
                StatusCode::NOT_FOUND,
                "tenant A turns AI on, so explain should reach the model"
            );
            assert_ne!(
                explain.status(),
                StatusCode::BAD_REQUEST,
                "the stand key answers for tenant A"
            );
        } else {
            assert_eq!(
                explain.status(),
                StatusCode::NOT_FOUND,
                "tenant B keeps the install default off"
            );
        }
    }
    Ok(())
}
