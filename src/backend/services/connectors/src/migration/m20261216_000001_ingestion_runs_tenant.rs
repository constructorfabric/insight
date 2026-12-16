use sea_orm_migration::prelude::*;

#[derive(Debug, DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if !manager.has_column("ingestion_runs", "tenant").await? {
            return Ok(());
        }
        let db = manager.get_connection();
        // INVARIANT: only a UUID string converts to BINARY(16); stage attempts cascade with their run.
        let deleted = db
            .execute_unprepared(
                "DELETE FROM ingestion_runs
                 WHERE tenant NOT REGEXP '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'",
            )
            .await?
            .rows_affected();
        if deleted > 0 {
            tracing::warn!(
                rows = deleted,
                "Sync runs with a tenant that is not a UUID were deleted."
            );
        }
        for ddl in [
            "ALTER TABLE ingestion_runs
                ADD COLUMN IF NOT EXISTS insight_tenant_id BINARY(16) NULL AFTER stand",
            "UPDATE ingestion_runs SET insight_tenant_id = UNHEX(REPLACE(tenant, '-', ''))",
            "ALTER TABLE ingestion_runs
                MODIFY insight_tenant_id BINARY(16) NOT NULL,
                DROP INDEX IF EXISTS instance_runs,
                DROP COLUMN tenant,
                ADD INDEX instance_runs (stand, insight_tenant_id, connector, source_id, started_at)",
        ] {
            db.execute_unprepared(ddl).await?;
        }
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom("we have only forward migrations".to_owned()))
    }
}

#[cfg(test)]
mod live_tests;
