use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement, Value,
};
use sea_orm_migration::{MigrationTrait, MigratorTrait, SchemaManager};
use uuid::Uuid;

use super::Migration;
use crate::migration::{Migrator, steps_before};

type R = Result<(), Box<dyn std::error::Error>>;

const TENANT: Uuid = Uuid::from_u128(0xA);

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL with CREATE DATABASE rights"]
async fn an_upgrade_removes_custom_metrics_and_keeps_the_column_for_old_replicas() -> R {
    let url = std::env::var("INTEGRATION_TESTS_MARIADB_URL")?;
    let (server, _) = url.rsplit_once('/').ok_or("database URL has no path")?;
    let scratch = format!(
        "analytics_custom_{}",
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
    Migrator::up(
        db,
        Some(steps_before("m20261221_000001_drop_custom_metrics")),
    )
    .await?;
    insert_metric(db, None, "managed", "managed_observation", None, "builtin").await?;
    insert_metric(
        db,
        Some(TENANT),
        "custom",
        "custom_observation_sql",
        Some("SELECT 1"),
        "custom",
    )
    .await?;

    Migrator::up(db, None).await?;
    Migration.up(&SchemaManager::new(db)).await?;

    assert_eq!(
        keys(db, "SELECT source_key AS k FROM metric_sources").await?,
        ["managed"],
        "only the managed source stays"
    );
    assert_eq!(
        keys(db, "SELECT metric_key AS k FROM metric_definitions").await?,
        ["managed.value"],
        "only the managed definition stays"
    );
    assert!(
        SchemaManager::new(db)
            .has_column("metric_sources", "observation_sql")
            .await?,
        "the column stays for the replicas of the previous release"
    );
    Ok(())
}

async fn insert_metric(
    db: &DatabaseConnection,
    tenant: Option<Uuid>,
    key: &str,
    kind: &str,
    sql: Option<&str>,
    origin: &str,
) -> R {
    let tenant = Value::Bytes(tenant.map(|id| id.as_bytes().to_vec()));
    let source = Uuid::now_v7();
    let measure = Uuid::now_v7();
    let definition = Uuid::now_v7();
    let statements = [
        (
            "INSERT INTO metric_sources \
                (id, insight_tenant_id, source_key, source_kind, source_ref, observation_sql, origin) \
             VALUES (?, ?, ?, ?, 'example_metric_observations', ?, ?)",
            vec![
                bytes(source),
                tenant.clone(),
                key.into(),
                kind.into(),
                sql.into(),
                origin.into(),
            ],
        ),
        (
            "INSERT INTO metric_source_measures (id, source_id, measure_key) VALUES (?, ?, 'value')",
            vec![bytes(measure), bytes(source)],
        ),
        (
            "INSERT INTO metric_definitions \
                (id, insight_tenant_id, metric_key, label, format, direction, entity_type, computation_type, origin) \
             VALUES (?, ?, ?, 'Example', 'integer', 'higher_is_better', 'person', 'sum', ?)",
            vec![
                bytes(definition),
                tenant,
                format!("{key}.value").into(),
                origin.into(),
            ],
        ),
        (
            "INSERT INTO metric_definition_inputs (id, metric_definition_id, input_role, source_measure_id) \
             VALUES (?, ?, 'value', ?)",
            vec![bytes(Uuid::now_v7()), bytes(definition), bytes(measure)],
        ),
    ];
    for (sql, values) in statements {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            sql,
            values,
        ))
        .await?;
    }
    Ok(())
}

fn bytes(id: Uuid) -> Value {
    Value::Bytes(Some(id.as_bytes().to_vec()))
}

async fn keys(db: &DatabaseConnection, sql: &str) -> Result<Vec<String>, sea_orm::DbErr> {
    db.query_all_raw(Statement::from_string(DbBackend::MySql, sql))
        .await?
        .iter()
        .map(|row| row.try_get::<String>("", "k"))
        .collect()
}

async fn connect(url: &str) -> Result<DatabaseConnection, sea_orm::DbErr> {
    let mut options = ConnectOptions::new(url.to_owned());
    options.max_connections(2).sqlx_logging(false);
    Database::connect(options).await
}
