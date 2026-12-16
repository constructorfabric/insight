use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
};
use sea_orm_migration::{MigrationTrait, MigratorTrait, SchemaManager};
use uuid::Uuid;

use super::Migration;
use crate::domain::connector_health::ConnectorHealthResponse;
use crate::domain::connector_schedules::Tenant;
use crate::domain::run_history::history;
use crate::migration::Migrator;

type R = Result<(), Box<dyn std::error::Error>>;

const MIGRATIONS_BEFORE_RENAME: u32 = 5;
const STAND: &str = "example";
const FIRST: Uuid = Uuid::from_u128(0xa000_0000_0000_4000_8000_0000_0000_0001);
const SECOND: Uuid = Uuid::from_u128(0xb000_0000_0000_4000_8000_0000_0000_0002);

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL with CREATE DATABASE rights"]
async fn an_upgrade_converts_each_uuid_tenant_and_deletes_the_other_runs() -> R {
    let url = std::env::var("INTEGRATION_TESTS_MARIADB_URL")?;
    let (server, _) = url.rsplit_once('/').ok_or("database URL has no path")?;
    let scratch = format!(
        "connectors_runs_tenant_{}",
        &Uuid::new_v4().simple().to_string()[..8]
    );
    let admin = connect(&url).await?;
    admin
        .execute_unprepared(&format!("CREATE DATABASE {scratch}"))
        .await?;
    let db = connect(&format!("{server}/{scratch}")).await?;

    let result = upgrade(&db).await;
    db.close().await?;
    admin
        .execute_unprepared(&format!("DROP DATABASE {scratch}"))
        .await?;
    result
}

async fn upgrade(db: &DatabaseConnection) -> R {
    Migrator::up(db, Some(MIGRATIONS_BEFORE_RENAME)).await?;
    let runs = [
        (run(1), FIRST.to_string()),
        (run(2), SECOND.to_string()),
        (run(3), "example-tenant".to_owned()),
    ];
    for (sync_id, tenant) in &runs {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            "INSERT INTO ingestion_runs(sync_id,stand,tenant,connector,source_id,workflow_name,started_at,execution,finished_at,status)
             VALUES (?,?,?,'jira','main','example',UTC_TIMESTAMP(3),UTC_TIMESTAMP(3),UTC_TIMESTAMP(3),'succeeded')",
            [sync_id.as_str().into(), STAND.into(), tenant.as_str().into()],
        ))
        .await?;
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            "INSERT INTO ingestion_stage_attempts(sync_id,stage,attempt,status,queued_at,waits,execution_key)
             VALUES (?,'bronze',1,'succeeded',UTC_TIMESTAMP(3),'[]','bronze:1')",
            [sync_id.as_str().into()],
        ))
        .await?;
    }

    Migrator::up(db, None).await?;
    Migration.up(&SchemaManager::new(db)).await?;

    assert_eq!(
        stored(
            db,
            "SELECT sync_id, insight_tenant_id FROM ingestion_runs ORDER BY sync_id"
        )
        .await?,
        [(run(1), FIRST), (run(2), SECOND)],
        "each UUID tenant converts, and the run with another tenant is deleted"
    );
    assert_eq!(
        strings(
            db,
            "SELECT sync_id AS v FROM ingestion_stage_attempts ORDER BY sync_id"
        )
        .await?,
        [run(1), run(2)],
        "the stage attempts of a deleted run go with it"
    );
    assert_eq!(
        strings(
            db,
            "SELECT COLUMN_NAME AS v FROM information_schema.STATISTICS
             WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 'ingestion_runs' AND INDEX_NAME = 'instance_runs'
             ORDER BY SEQ_IN_INDEX"
        )
        .await?,
        ["stand", "insight_tenant_id", "connector", "source_id", "started_at"]
    );
    assert_eq!(
        strings(
            db,
            "SELECT CONCAT(COLUMN_NAME, ' ', COLUMN_TYPE, ' ', IS_NULLABLE) AS v FROM information_schema.COLUMNS
             WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 'ingestion_runs'
               AND COLUMN_NAME IN ('tenant', 'insight_tenant_id')"
        )
        .await?,
        ["insight_tenant_id binary(16) NO"]
    );

    for (tenant, own, other) in [(FIRST, run(1), run(2)), (SECOND, run(2), run(1))] {
        let read = history::runs(db, STAND, "jira", tenant_of(tenant)?, Some("main")).await?;
        let ids: Vec<_> = read.iter().map(|run| run.sync_id.clone()).collect();
        assert_eq!(
            ids,
            std::slice::from_ref(&own),
            "tenant {tenant} reads only its own run, not {other}"
        );

        let mut health = ConnectorHealthResponse {
            as_of: String::new(),
            checked_at: None,
            typical_read_interval_ms: None,
            history_available: false,
            sync_actions_available: false,
            schedule_read_error: None,
            history_read_error: None,
            connectors: Vec::new(),
        };
        history::enrich(db, STAND, tenant_of(tenant)?, &mut health).await?;
        let seen: Vec<_> = health
            .connectors
            .iter()
            .map(|row| {
                (
                    row.tenant_id.clone(),
                    row.latest_run.as_ref().map(|run| run.sync_id.clone()),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [(tenant.to_string(), Some(own))],
            "the health read of tenant {tenant} holds only its own instance"
        );
    }
    Ok(())
}

fn tenant_of(id: Uuid) -> Result<Tenant, &'static str> {
    Tenant::parse(id).ok_or("a test tenant is nil")
}

fn run(n: u128) -> String {
    Uuid::from_u128(0x2000_0000_0000_4000_8000_0000_0000_0000 + n).to_string()
}

async fn connect(url: &str) -> Result<DatabaseConnection, sea_orm::DbErr> {
    let mut options = ConnectOptions::new(url);
    options.max_connections(1).sqlx_logging(false);
    Database::connect(options).await
}

async fn stored(
    db: &DatabaseConnection,
    query: &str,
) -> Result<Vec<(String, Uuid)>, sea_orm::DbErr> {
    db.query_all_raw(Statement::from_string(DbBackend::MySql, query))
        .await?
        .iter()
        .map(|row| {
            Ok((
                row.try_get("", "sync_id")?,
                row.try_get("", "insight_tenant_id")?,
            ))
        })
        .collect()
}

async fn strings(db: &DatabaseConnection, query: &str) -> Result<Vec<String>, sea_orm::DbErr> {
    db.query_all_raw(Statement::from_string(DbBackend::MySql, query))
        .await?
        .iter()
        .map(|row| row.try_get("", "v"))
        .collect()
}
