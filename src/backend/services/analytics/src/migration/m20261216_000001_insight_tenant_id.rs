use sea_orm_migration::prelude::*;

// WORKAROUND: MariaDB does not rewrite a generated column on RENAME COLUMN when the
// table was first opened under an alias (error 1054). CHANGE COLUMN states the new
// expression. `IF EXISTS` makes a re-run, or a node that already renamed, a no-op.
const RENAMES: &[&str] = &[
    "ALTER TABLE metric_sources
        CHANGE COLUMN IF EXISTS tenant_id insight_tenant_id BINARY(16) NULL,
        CHANGE COLUMN IF EXISTS tenant_id_sentinel insight_tenant_id_sentinel BINARY(16)
            GENERATED ALWAYS AS (COALESCE(insight_tenant_id, 0x00000000000000000000000000000000)) STORED",
    "ALTER TABLE metric_definitions
        CHANGE COLUMN IF EXISTS tenant_id insight_tenant_id BINARY(16) NULL,
        CHANGE COLUMN IF EXISTS tenant_id_sentinel insight_tenant_id_sentinel BINARY(16)
            GENERATED ALWAYS AS (COALESCE(insight_tenant_id, 0x00000000000000000000000000000000)) STORED",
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
