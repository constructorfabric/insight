use serde::Deserialize;

use super::{Error, Instance, Tenant};

const CONFIGURED_INSTANCE_SQL: &str = "SELECT connector \
    FROM ingestion_history.sync_events \
    CROSS JOIN (SELECT tick_id AS completed_tick \
        FROM ingestion_history.sync_events WHERE event = 'sweep.completed' \
        ORDER BY ts DESC LIMIT 1) AS latest_completed_pass \
    WHERE event = 'connector.configured' AND tick_id = completed_tick \
        AND connector = ? AND source_id = ? AND tenant_id = ? \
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
        .system_query(CONFIGURED_INSTANCE_SQL)
        .bind(instance.connector.as_str())
        .bind(instance.source_id.as_str())
        .bind(tenant.to_string())
        .fetch_optional::<ConfiguredInstanceRecord>()
        .await?
        .ok_or_else(|| Error::NotFound {
            connector: instance.connector.as_str().to_owned(),
            source_id: instance.source_id.as_str().to_owned(),
        })?;
    drop(record.connector);
    Ok(())
}
