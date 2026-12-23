use sea_orm::DbErr;
use sea_orm_migration::prelude::*;

const STEPS: [&str; 2] = [
    "CREATE TABLE IF NOT EXISTS scoring_config_version (
    version BIGINT UNSIGNED NOT NULL,
    document JSON NOT NULL,
    created_by CHAR(36) NOT NULL,
    created_at DATETIME(6) NOT NULL,
    PRIMARY KEY (version)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci",
    "CREATE TABLE IF NOT EXISTS scoring_run (
    id CHAR(36) NOT NULL,
    document JSON NOT NULL,
    created_by CHAR(36) NOT NULL,
    created_at DATETIME(6) NOT NULL,
    PRIMARY KEY (id),
    KEY scoring_run_created (created_at, id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci",
];

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &'static str {
        "m20261128_000014_scoring"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        for step in STEPS {
            db.execute_unprepared(step).await?;
        }
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "dropping the scoring tables would erase published scores".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::STEPS;

    #[test]
    fn every_step_is_one_that_runs_again_without_change() {
        assert!(!STEPS.is_empty());
        for statement in STEPS {
            assert!(
                statement.contains("IF NOT EXISTS"),
                "should be guarded: {statement}"
            );
        }
    }

    #[test]
    fn the_tables_keep_each_version() {
        let created = STEPS.join("\n");
        assert!(created.contains("scoring_config_version"));
        assert!(created.contains("scoring_run"));
        assert!(created.contains("PRIMARY KEY (version)"));
        assert!(created.contains("PRIMARY KEY (id)"));
    }
}
