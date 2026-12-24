use sea_orm::DbErr;
use sea_orm_migration::prelude::*;

use super::m20261221_000017_insight_tenant_id::tables;

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &'static str {
        "m20261224_000018_tenant_without_default"
    }
}

/// SAFETY: every store insert names the tenant. Without a default, an insert
/// that leaves it out fails instead of landing in the install tenant.
#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();

        for table in tables() {
            db.execute_unprepared(&format!(
                "ALTER TABLE {table} ALTER COLUMN insight_tenant_id DROP DEFAULT"
            ))
            .await?;
        }

        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "a default tenant would hide an insert that names none".to_owned(),
        ))
    }
}

#[cfg(test)]
#[path = "m20261224_000018_tenant_without_default/live_tests.rs"]
mod live_tests;
