use sea_orm_migration::prelude::*;

pub(crate) const ADD_MISSING_NUMERATOR: &str = "ALTER TABLE metric_definitions \
     ADD COLUMN IF NOT EXISTS missing_numerator ENUM('null','zero') NOT NULL DEFAULT 'null' \
     AFTER denominator_aggregation";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(ADD_MISSING_NUMERATOR)
            .await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom("we have only forward migrations".to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::ADD_MISSING_NUMERATOR;

    #[test]
    fn the_column_defaults_to_null_and_accepts_only_zero() {
        assert!(
            ADD_MISSING_NUMERATOR
                .contains("missing_numerator ENUM('null','zero') NOT NULL DEFAULT 'null'")
        );
        assert!(ADD_MISSING_NUMERATOR.contains("ADD COLUMN IF NOT EXISTS"));
    }
}

#[cfg(test)]
#[path = "m20261217_000001_ratio_missing_numerator/live_tests.rs"]
mod live_tests;
