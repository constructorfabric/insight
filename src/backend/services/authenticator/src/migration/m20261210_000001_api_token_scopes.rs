use sea_orm_migration::prelude::*;

const ADD_SCOPES: &str = "ALTER TABLE api_tokens
    ADD COLUMN IF NOT EXISTS scopes VARCHAR(128) NOT NULL DEFAULT 'sql:read' AFTER hint";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(ADD_SCOPES)
            .await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom("we have only forward migrations".to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::ADD_SCOPES;

    #[test]
    fn a_token_made_before_scopes_keeps_only_the_sql_api() {
        assert!(
            ADD_SCOPES.contains("DEFAULT 'sql:read'"),
            "existing rows must get the SQL API scope only: {ADD_SCOPES}"
        );
    }
}
