use sea_orm_migration::prelude::*;

// INVARIANT: MariaDB rewrites the generated sentinel to read the renamed column, and the
// unique keys follow the renamed sentinel. `IF EXISTS` makes a re-run a no-op.
const RENAMES: &[&str] = &[
    "ALTER TABLE metric_sources
        RENAME COLUMN IF EXISTS tenant_id TO insight_tenant_id,
        RENAME COLUMN IF EXISTS tenant_id_sentinel TO insight_tenant_id_sentinel",
    "ALTER TABLE metric_definitions
        RENAME COLUMN IF EXISTS tenant_id TO insight_tenant_id,
        RENAME COLUMN IF EXISTS tenant_id_sentinel TO insight_tenant_id_sentinel",
];

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let conn = manager.get_connection();
        for statement in RENAMES {
            conn.execute_unprepared(statement).await?;
        }
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom("we have only forward migrations".to_owned()))
    }
}

#[cfg(test)]
#[path = "m20261216_000001_insight_tenant_id/live_tests.rs"]
mod live_tests;
