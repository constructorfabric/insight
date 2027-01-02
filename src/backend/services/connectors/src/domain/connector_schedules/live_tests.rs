use chrono::{Duration, Utc};

use uuid::Uuid;

use super::{Error, Instance, Tenant, membership};

const TENANT: Tenant =
    match Tenant::parse(Uuid::from_u128(0xa000_0000_0000_4000_8000_0000_0000_0001)) {
        Some(tenant) => tenant,
        None => panic!("the test tenant is nil"),
    };
const NEIGHBOUR: Tenant =
    match Tenant::parse(Uuid::from_u128(0xb000_0000_0000_4000_8000_0000_0000_0002)) {
        Some(tenant) => tenant,
        None => panic!("the test tenant is nil"),
    };

type R = Result<(), Box<dyn std::error::Error>>;

async fn configured_instances_follow_the_latest_completed_tick(
    ch: &insight_clickhouse::Client,
) -> R {
    ch.system_query("TRUNCATE TABLE ingestion_history.sync_events")
        .execute()
        .await?;

    let now = Utc::now();
    let older_ms = (now - Duration::minutes(30)).timestamp_millis();
    let configured_ms = (now - Duration::minutes(20)).timestamp_millis();
    let pass_completed_ms = (now - Duration::minutes(10)).timestamp_millis();
    let incomplete_pass_ms = (now - Duration::minutes(5)).timestamp_millis();

    ch.system_query(
        "INSERT INTO ingestion_history.sync_events \
         (ts, tick_id, connector, insight_tenant_id, source_id, event, schedules, \
          schedule_timezone, schedule_origin, schedule_suspended) VALUES \
         (fromUnixTimestamp64Milli(?), 'tick-old', 'example-tracker', 'a0000000-0000-4000-8000-000000000001', 'main', \
          'connector.configured', ['0 1 * * *'], 'UTC', 'descriptor', false), \
         (fromUnixTimestamp64Milli(?), 'tick-old', 'example-tracker', 'a0000000-0000-4000-8000-000000000001', 'old-only', \
          'connector.configured', ['0 2 * * *'], 'UTC', 'descriptor', false), \
         (fromUnixTimestamp64Milli(?), 'tick-completed', 'example-tracker', 'a0000000-0000-4000-8000-000000000001', 'main', \
          'connector.configured', ['0 5 * * *', '0 17 * * *'], 'UTC', 'api', true), \
         (fromUnixTimestamp64Milli(?), 'tick-completed', 'example-tracker', 'b0000000-0000-4000-8000-000000000002', 'second', \
          'connector.configured', ['0 7 * * *'], '', 'annotation', false), \
         (fromUnixTimestamp64Milli(?), 'tick-open', 'example-tracker', 'a0000000-0000-4000-8000-000000000001', 'main', \
          'connector.configured', ['0 23 * * *'], 'UTC', 'descriptor', false), \
         (fromUnixTimestamp64Milli(?), 'tick-open', 'example-tracker', 'a0000000-0000-4000-8000-000000000001', 'open-only', \
          'connector.configured', ['0 23 * * *'], 'UTC', 'descriptor', false), \
         (fromUnixTimestamp64Milli(?), 'tick-completed', '', '', '', 'sweep.completed', [], '', '', false), \
         (fromUnixTimestamp64Milli(?), 'tick-old', '', '', '', 'sweep.completed', [], '', '', false)",
    )
    .bind(older_ms)
    .bind(older_ms)
    .bind(configured_ms)
    .bind(configured_ms)
    .bind(incomplete_pass_ms)
    .bind(incomplete_pass_ms)
    .bind(pass_completed_ms)
    .bind(older_ms)
    .execute()
    .await?;

    ch.system_query(
        "INSERT INTO ingestion_history.sync_events \
         (ts, tick_id, connector, insight_tenant_id, source_id, event) VALUES \
         (fromUnixTimestamp64Milli(?), 'tick-completed', 'example-tracker', \
          'a0000000-0000-4000-8000-000000000001', 'no-schedule', 'connector.configured')",
    )
    .bind(configured_ms)
    .execute()
    .await?;

    for source in ["main", "no-schedule"] {
        membership::require(ch, TENANT, &Instance::parse("example-tracker", source)?).await?;
    }
    membership::require(
        ch,
        NEIGHBOUR,
        &Instance::parse("example-tracker", "second")?,
    )
    .await?;

    for (tenant, source) in [
        (TENANT, "old-only"),
        (TENANT, "open-only"),
        (TENANT, "second"),
        (NEIGHBOUR, "main"),
    ] {
        assert!(
            matches!(
                membership::require(ch, tenant, &Instance::parse("example-tracker", source)?).await,
                Err(Error::NotFound { .. })
            ),
            "{source} is absent from the latest completed tick of {tenant}"
        );
    }
    ch.system_query("TRUNCATE TABLE ingestion_history.sync_events")
        .execute()
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_CLICKHOUSE_URL"]
async fn membership_reads_only_instances_in_the_newest_sealed_tick() -> R {
    let _guard = crate::test_support::SYNC_EVENTS_LOCK.lock().await;
    let url = std::env::var("INTEGRATION_TESTS_CLICKHOUSE_URL")?;
    let mut config = insight_clickhouse::Config::new(url, "default");
    if let (Ok(user), Ok(password)) = (
        std::env::var("INTEGRATION_TESTS_CLICKHOUSE_USER"),
        std::env::var("INTEGRATION_TESTS_CLICKHOUSE_PASSWORD"),
    ) {
        config = config.with_auth(user, password);
    }
    let ch = insight_clickhouse::Client::new(config);
    ch.system_query("CREATE DATABASE IF NOT EXISTS ingestion_history")
        .execute()
        .await?;
    let migration = include_str!(
        "../../../../../../ingestion/scripts/migrations/20260827000000_connector-sync-history.sql"
    );
    let sql = migration
        .lines()
        .filter(|line| !line.trim_start().starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n");
    for statement in sql
        .split(';')
        .filter(|statement| !statement.trim().is_empty())
    {
        ch.system_query(statement).execute().await?;
    }
    configured_instances_follow_the_latest_completed_tick(&ch).await
}
