use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement, Value,
};
use sea_orm_migration::{MigrationTrait, MigratorTrait, SchemaManager};
use uuid::Uuid;

use super::Migration;
use crate::domain::metric_definitions::listing::list_definition_views;
use crate::migration::Migrator;

type R = Result<(), Box<dyn std::error::Error>>;

const TENANT_A: Uuid = Uuid::from_u128(0xa000_0000_0000_4000_8000_0000_0000_0001);
const TENANT_B: Uuid = Uuid::from_u128(0xb000_0000_0000_4000_8000_0000_0000_0002);

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL with CREATE DATABASE rights"]
async fn an_upgrade_keeps_every_row_and_each_tenant_reads_only_its_own() -> R {
    let url = std::env::var("INTEGRATION_TESTS_MARIADB_URL")?;
    let (server, _) = url.rsplit_once('/').ok_or("database URL has no path")?;
    let scratch = format!(
        "analytics_upgrade_{}",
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
    let before = crate::migration::steps_before("m20261216_000001_insight_tenant_id");
    Migrator::up(db, Some(before)).await?;
    open_under_alias(db).await?;
    for (tenant, key) in [
        (None, "shared"),
        (Some(TENANT_A), "only_a"),
        (Some(TENANT_B), "only_b"),
    ] {
        insert_old_shape(db, tenant, key).await?;
    }

    Migrator::up(db, Some(1)).await?;
    Migration.up(&SchemaManager::new(db)).await?;

    for table in ["metric_sources", "metric_definitions"] {
        assert_eq!(
            tenants(db, table).await?,
            [None, Some(TENANT_A), Some(TENANT_B)],
            "{table}: the rename keeps every row and its tenant"
        );
    }
    assert!(
        insert_old_shape(db, None, "shared").await.is_err(),
        "the unique key still refuses a second built-in row with the same key"
    );

    for (reader, own, other) in [
        (TENANT_A, "custom.only_a", "custom.only_b"),
        (TENANT_B, "custom.only_b", "custom.only_a"),
    ] {
        let listed: Vec<String> = list_definition_views(db, reader, true)
            .await
            .map_err(|error| format!("{error:?}"))?
            .metrics
            .into_iter()
            .map(|view| view.metric_key)
            .collect();
        assert!(
            listed.contains(&"custom.shared".to_owned()),
            "{reader}: reads the built-in row"
        );
        assert!(
            listed.contains(&own.to_owned()),
            "{reader}: reads its own row"
        );
        assert!(
            !listed.contains(&other.to_owned()),
            "{reader}: must not read the row of the other tenant"
        );
    }
    Ok(())
}

// WORKAROUND: the service reads these tables under an alias. After an aliased first
// open, MariaDB skips the generated-column rewrite on RENAME COLUMN (error 1054).
async fn open_under_alias(db: &DatabaseConnection) -> Result<(), sea_orm::DbErr> {
    for table in ["metric_sources", "metric_definitions"] {
        db.execute_unprepared(&format!("SELECT COUNT(*) FROM {table} AS aliased"))
            .await?;
    }
    Ok(())
}

async fn insert_old_shape(
    db: &DatabaseConnection,
    tenant: Option<Uuid>,
    key: &str,
) -> Result<(), sea_orm::DbErr> {
    let column = if db_has_old_column(db).await? {
        "tenant_id"
    } else {
        "insight_tenant_id"
    };
    let tenant = Value::Bytes(tenant.map(|id| id.as_bytes().to_vec()));
    let origin = if matches!(tenant, Value::Bytes(None)) {
        "builtin"
    } else {
        "custom"
    };

    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::MySql,
        format!(
            "INSERT INTO metric_sources (id, {column}, source_key, source_kind, source_ref, origin) \
             VALUES (?, ?, ?, 'managed_observation', 'example', ?)"
        ),
        [
            Value::Bytes(Some(Uuid::now_v7().as_bytes().to_vec())),
            tenant.clone(),
            Value::from(key),
            Value::from(origin),
        ],
    ))
    .await?;
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::MySql,
        format!(
            "INSERT INTO metric_definitions \
                (id, {column}, metric_key, label, format, direction, entity_type, computation_type, origin) \
             VALUES (?, ?, ?, 'Example', 'integer', 'higher_is_better', 'person', 'sum', ?)"
        ),
        [
            Value::Bytes(Some(Uuid::now_v7().as_bytes().to_vec())),
            tenant,
            Value::from(format!("custom.{key}")),
            Value::from(origin),
        ],
    ))
    .await?;
    Ok(())
}

async fn db_has_old_column(db: &DatabaseConnection) -> Result<bool, sea_orm::DbErr> {
    SchemaManager::new(db)
        .has_column("metric_definitions", "tenant_id")
        .await
}

async fn tenants(
    db: &DatabaseConnection,
    table: &str,
) -> Result<Vec<Option<Uuid>>, sea_orm::DbErr> {
    db.query_all_raw(Statement::from_string(
        DbBackend::MySql,
        format!("SELECT insight_tenant_id FROM {table} ORDER BY insight_tenant_id"),
    ))
    .await?
    .iter()
    .map(|row| row.try_get::<Option<Uuid>>("", "insight_tenant_id"))
    .collect()
}

async fn connect(url: &str) -> Result<DatabaseConnection, sea_orm::DbErr> {
    let mut options = ConnectOptions::new(url.to_owned());
    options.max_connections(2).sqlx_logging(false);
    Database::connect(options).await
}
