use sea_orm_migration::prelude::*;

#[derive(Debug, DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let connection = manager.get_connection();
        connection
            .execute_unprepared(
                "CREATE TABLE IF NOT EXISTS connector_suspensions (
                    connector VARCHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
                    source_id VARCHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
                    manual_paused BOOLEAN NOT NULL DEFAULT FALSE,
                    manual_revision CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NULL,
                    legacy_paused BOOLEAN NOT NULL DEFAULT FALSE,
                    catalog_generation CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NULL,
                    PRIMARY KEY (connector, source_id)
                )",
            )
            .await?;
        connection
            .execute_unprepared(
                "CREATE TABLE IF NOT EXISTS connector_cutover_pause (
                    id TINYINT UNSIGNED NOT NULL PRIMARY KEY,
                    phase ENUM('active', 'catalog') NOT NULL,
                    generation CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
                    CONSTRAINT chk_connector_cutover_pause_id CHECK (id = 1)
                )",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom("we have only forward migrations".to_owned()))
    }
}
