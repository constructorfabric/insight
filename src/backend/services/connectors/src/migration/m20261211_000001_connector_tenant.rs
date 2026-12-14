use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::prelude::*;
use uuid::Uuid;

#[derive(Debug, DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for ddl in [
            "ALTER TABLE connector_schedules
                ADD COLUMN IF NOT EXISTS insight_tenant_id BINARY(16) NOT NULL DEFAULT UNHEX(REPEAT('00', 16)) FIRST",
            "ALTER TABLE connector_schedules ALTER COLUMN insight_tenant_id DROP DEFAULT",
            "ALTER TABLE connector_schedules
                DROP PRIMARY KEY, ADD PRIMARY KEY (insight_tenant_id, connector, source_id)",
            "ALTER TABLE connector_suspensions
                ADD COLUMN IF NOT EXISTS insight_tenant_id BINARY(16) NOT NULL DEFAULT UNHEX(REPEAT('00', 16)) FIRST",
            "ALTER TABLE connector_suspensions ALTER COLUMN insight_tenant_id DROP DEFAULT",
            "ALTER TABLE connector_suspensions
                DROP PRIMARY KEY, ADD PRIMARY KEY (insight_tenant_id, connector, source_id)",
            "CREATE OR REPLACE SQL SECURITY DEFINER VIEW connector_schedule_requests_v3 AS
                SELECT insight_tenant_id, connector, source_id, revision, crons, resources FROM connector_schedules",
        ] {
            manager.get_connection().execute_unprepared(ddl).await?;
        }

        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom("we have only forward migrations".to_owned()))
    }
}

const TENANT_TABLES: [&str; 2] = ["connector_schedules", "connector_suspensions"];

pub(crate) async fn claim_unowned(db: &DatabaseConnection, tenant: Uuid) -> Result<(), DbErr> {
    for table in TENANT_TABLES {
        let claim = format!(
            "UPDATE {table} SET insight_tenant_id = ?
             WHERE insight_tenant_id = UNHEX(REPEAT('00', 16))
               AND (connector, source_id) NOT IN (
                 SELECT connector, source_id FROM {table} WHERE insight_tenant_id = ?
               )"
        );
        let claimed = db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::MySql,
                &claim,
                [tenant.into(), tenant.into()],
            ))
            .await?
            .rows_affected();
        if claimed > 0 {
            tracing::info!(
                table,
                rows = claimed,
                %tenant,
                "Rows without a tenant moved to the install tenant."
            );
        }

        let left = unowned(db, table).await?;
        if left > 0 {
            tracing::warn!(
                table,
                rows = left,
                %tenant,
                "Rows without a tenant stay on the nil tenant. The install tenant holds rows with the same connector and source id."
            );
        }
    }
    Ok(())
}

pub(crate) async fn report_unowned(db: &DatabaseConnection) -> Result<(), DbErr> {
    for table in TENANT_TABLES {
        let left = unowned(db, table).await?;
        if left > 0 {
            tracing::warn!(
                table,
                rows = left,
                "Rows without a tenant stay on the nil tenant. They stay hidden until migrate runs with the install tenant."
            );
        }
    }
    Ok(())
}

async fn unowned(db: &DatabaseConnection, table: &str) -> Result<i64, DbErr> {
    let count = format!(
        "SELECT COUNT(*) AS n FROM {table} WHERE insight_tenant_id = UNHEX(REPEAT('00', 16))"
    );
    let row = db
        .query_one_raw(Statement::from_string(DbBackend::MySql, count))
        .await?
        .ok_or_else(|| DbErr::RecordNotFound(format!("no row count for {table}")))?;
    row.try_get("", "n")
}

#[cfg(test)]
mod live_tests;
