use serde::Deserialize;

use super::{Error, Instance, Tenant};

const CONFIGURED_INSTANCE_SQL: &str = "SELECT connector \
    FROM ingestion_history.sync_events \
    CROSS JOIN (SELECT tick_id AS completed_tick \
        FROM ingestion_history.sync_events WHERE event = 'sweep.completed' \
        ORDER BY ts DESC LIMIT 1) AS latest_completed_pass \
    WHERE event = 'connector.configured' AND tick_id = completed_tick \
        AND connector = ? AND source_id = ? AND insight_tenant_id = ? \
    ORDER BY ts DESC LIMIT 1";

#[derive(Debug, Deserialize, clickhouse::Row)]
struct ConfiguredInstanceRecord {
    connector: String,
}

pub(super) async fn require(
    ch: &insight_clickhouse::Client,
    tenant: Tenant,
    instance: &Instance,
) -> Result<(), Error> {
    let record = ch
        .tenant_query(tenant.id(), CONFIGURED_INSTANCE_SQL)?
        .bind(instance.connector.as_str())
        .bind(instance.source_id.as_str())
        .bind(tenant.to_string())
        .fetch_optional::<ConfiguredInstanceRecord>()
        .await
        .map_err(insight_clickhouse::Error::from)?
        .ok_or_else(|| Error::NotFound {
            connector: instance.connector.as_str().to_owned(),
            source_id: instance.source_id.as_str().to_owned(),
        })?;
    drop(record.connector);
    Ok(())
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::{Instance, Tenant, require};

    #[tokio::test]
    async fn a_membership_read_spends_its_tenant_s_quota() -> Result<(), Box<dyn std::error::Error>>
    {
        let capture = insight_clickhouse::test_support::Capture::start().await?;
        let ch = insight_clickhouse::Client::new(insight_clickhouse::Config::new(
            capture.url(),
            "default",
        ));
        let tenants = [0x0004_391a_u128, 0x0004_391b]
            .map(|id| Tenant::parse(Uuid::from_u128(id)).ok_or("the test tenant is nil"));
        let instance = Instance::parse("example-connector", "main")?;

        for tenant in tenants {
            let _ = require(&ch, tenant?, &instance).await;
        }

        let keys: Vec<Option<String>> = capture
            .received()
            .iter()
            .map(|query| query.pair("quota_key").map(str::to_owned))
            .collect();
        assert_eq!(
            keys,
            [0x0004_391a_u128, 0x0004_391b].map(|id| Some(Uuid::from_u128(id).to_string()))
        );
        Ok(())
    }
}
