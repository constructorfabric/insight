use sea_orm::DbErr;
use sea_orm_migration::prelude::*;

const ADD_INDEX: &str = "ALTER TABLE scoring_person_role
    ADD INDEX IF NOT EXISTS scoring_person_role_open (valid_to)";

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &'static str {
        "m20261210_000016_scoring_open_rows"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(ADD_INDEX)
            .await?;

        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE scoring_person_role DROP INDEX IF EXISTS scoring_person_role_open",
            )
            .await?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::ADD_INDEX;

    #[test]
    fn the_index_is_added_once_and_runs_again_without_change() {
        assert!(ADD_INDEX.contains("ADD INDEX IF NOT EXISTS"), "{ADD_INDEX}");
        assert!(ADD_INDEX.ends_with("(valid_to)"), "{ADD_INDEX}");
    }
}
