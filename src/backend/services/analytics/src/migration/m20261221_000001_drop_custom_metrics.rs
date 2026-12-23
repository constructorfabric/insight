use sea_orm_migration::prelude::*;

// INVARIANT: definitions go first. Their inputs hold the custom measures with
// ON DELETE RESTRICT, and the measures cascade from their source.
// INVARIANT: the previous release reads `metric_sources.observation_sql` while this
// pre-upgrade migration runs. Drop the column only in a later release (#4613).
pub(crate) const DROP_CUSTOM_METRICS: &[&str] = &[
    "DELETE FROM metric_definitions WHERE origin = 'custom'",
    "DELETE FROM metric_sources WHERE source_kind = 'custom_observation_sql'",
];

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let conn = manager.get_connection();
        for statement in DROP_CUSTOM_METRICS {
            conn.execute_unprepared(statement).await?;
        }
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom("we have only forward migrations".to_owned()))
    }
}

#[cfg(test)]
#[path = "m20261221_000001_drop_custom_metrics/live_tests.rs"]
mod live_tests;
