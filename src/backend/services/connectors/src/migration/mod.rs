pub(crate) mod m20261110_000001_connector_schedules;

mod m20261124_000001_ingestion_history;
mod m20261125_000001_history_retention;
mod m20261130_000001_connector_suspensions;
pub(crate) mod m20261211_000001_connector_tenant;
mod m20261216_000001_ingestion_runs_tenant;
mod m20261217_000001_connector_settings_unapplied;
mod m20261229_000001_connector_bundle_unapplied;

use sea_orm_migration::prelude::*;

#[derive(Debug)]
pub(crate) struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20261110_000001_connector_schedules::Migration),
            Box::new(m20261124_000001_ingestion_history::Migration),
            Box::new(m20261125_000001_history_retention::Migration),
            Box::new(m20261130_000001_connector_suspensions::Migration),
            Box::new(m20261211_000001_connector_tenant::Migration),
            Box::new(m20261216_000001_ingestion_runs_tenant::Migration),
            Box::new(m20261217_000001_connector_settings_unapplied::Migration),
            Box::new(m20261229_000001_connector_bundle_unapplied::Migration),
        ]
    }
}

pub(crate) const REQUIRED_CHECKS_BY_TABLE: &[(&str, &[&str])] = &[(
    "connector_schedules",
    m20261110_000001_connector_schedules::REQUIRED_CHECKS,
)];
