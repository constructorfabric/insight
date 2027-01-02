use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
};
use sea_orm_migration::{MigrationTrait, MigratorTrait, SchemaManager};
use uuid::Uuid;

use super::Migration;
use crate::migration::Migrator;

type R = Result<(), Box<dyn std::error::Error>>;

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL with CREATE DATABASE rights"]
async fn an_upgrade_adds_missing_numerator_with_default_null() -> R {
    let url = std::env::var("INTEGRATION_TESTS_MARIADB_URL")?;
    let (server, _) = url.rsplit_once('/').ok_or("database URL has no path")?;
    let scratch = format!(
        "analytics_ratio_{}",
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
    let before = crate::migration::steps_before("m20261217_000001_ratio_missing_numerator");
    Migrator::up(db, Some(before)).await?;
    assert!(
        !SchemaManager::new(db)
            .has_column("metric_definitions", "missing_numerator")
            .await?,
        "the column arrives with this migration"
    );

    Migration.up(&SchemaManager::new(db)).await?;
    Migration.up(&SchemaManager::new(db)).await?;

    let rows = db
        .query_all_raw(Statement::from_string(
            DbBackend::MySql,
            "SELECT COLUMN_TYPE AS column_type, COLUMN_DEFAULT AS column_default \
             FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = DATABASE() \
               AND TABLE_NAME = 'metric_definitions' \
               AND COLUMN_NAME = 'missing_numerator'",
        ))
        .await?;
    assert_eq!(rows.len(), 1, "the column exists after a second run");
    let row = &rows[0];
    assert_eq!(
        row.try_get::<String>("", "column_type")?,
        "enum('null','zero')"
    );
    assert_eq!(row.try_get::<String>("", "column_default")?, "'null'");
    Ok(())
}

async fn connect(url: &str) -> Result<DatabaseConnection, sea_orm::DbErr> {
    let mut options = ConnectOptions::new(url.to_owned());
    options.max_connections(2).sqlx_logging(false);
    Database::connect(options).await
}
