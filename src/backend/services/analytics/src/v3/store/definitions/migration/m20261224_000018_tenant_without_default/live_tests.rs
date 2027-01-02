use sea_orm::{ConnectionTrait as _, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::MigratorTrait as _;
use uuid::Uuid;

use super::super::scratch::Scratch;
use super::super::{INSTALL_TENANT, Migrator, migrate};

type R = Result<(), Box<dyn std::error::Error>>;

const TENANT: Uuid = Uuid::from_u128(0xa000_0000_0000_4000_8000_0000_0000_0001);

const WITH_THE_DEFAULT: u32 = 17;

#[tokio::test]
async fn after_an_upgrade_no_table_has_a_default_tenant_and_an_insert_without_one_fails() -> R {
    let Some(scratch) = Scratch::create("t18_upgrade").await? else {
        return Ok(());
    };

    let result = async {
        let db = &scratch.db;
        INSTALL_TENANT
            .scope(Some(TENANT), Migrator::up(db, Some(WITH_THE_DEFAULT)))
            .await?;
        run(db, &insert_without_tenant("before")).await?;

        for _ in 0..2 {
            migrate(db, Some(TENANT)).await?;
        }

        assert_eq!(
            count(
                db,
                "SELECT COUNT(*) FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = DATABASE() \
                 AND COLUMN_NAME = 'insight_tenant_id' AND COLUMN_DEFAULT IS NOT NULL"
            )
            .await?,
            0,
            "no table keeps a default on the tenant"
        );
        assert_eq!(
            count(
                db,
                &format!(
                    "SELECT COUNT(*) FROM metrics WHERE id = 'before' AND insight_tenant_id = X'{}'",
                    TENANT.simple()
                )
            )
            .await?,
            1,
            "a row written under the default keeps its tenant"
        );
        assert!(
            run(db, &insert_without_tenant("after")).await.is_err(),
            "an insert without the tenant fails"
        );
        Ok(())
    }
    .await;

    scratch.drop().await?;
    result
}

fn insert_without_tenant(id: &str) -> String {
    format!(
        "INSERT INTO metrics (id, name, body, updated_at) VALUES ('{id}', '{id}', '{{}}', UTC_TIMESTAMP(6))"
    )
}

async fn count(db: &DatabaseConnection, sql: &str) -> Result<i64, sea_orm::DbErr> {
    let row = db
        .query_one_raw(Statement::from_string(DbBackend::MySql, sql.to_owned()))
        .await?
        .ok_or_else(|| sea_orm::DbErr::Custom(format!("no row: {sql}")))?;

    row.try_get_by_index::<i64>(0)
}

async fn run(db: &DatabaseConnection, sql: &str) -> Result<(), sea_orm::DbErr> {
    db.execute_unprepared(sql).await?;

    Ok(())
}
