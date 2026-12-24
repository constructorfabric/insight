use sea_orm::{DatabaseConnection, Statement};
use sea_orm_migration::prelude::*;
use uuid::Uuid;

const UNNAMED: &str = "migration";

const FIRST: &str = "m20260907_000001_definitions";

const LEDGER: &str = "seaql_migrations";

tokio::task_local! {
    static INSTALL_TENANT: Option<Uuid>;
}

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20260907_000001_definitions::Migration),
            Box::new(m20260916_000002_datasets::Migration),
            Box::new(m20260924_000003_folders::Migration),
            Box::new(m20260928_000004_tags::Migration),
            Box::new(m20260928_000005_pins::Migration),
            Box::new(m20260928_000006_alerts::Migration),
            Box::new(m20261014_000007_alert_conditions::Migration),
            Box::new(m20261015_000008_alert_context_columns::Migration),
            Box::new(m20261021_000009_definition_ids::Migration),
            Box::new(m20261021_000010_alert_metric_name::Migration),
            Box::new(m20261021_000011_dashboard_ownership::Migration),
            Box::new(m20261026_000012_folders_lock::Migration),
            Box::new(m20261124_000013_personal_metrics::Migration),
            Box::new(m20261128_000014_scoring::Migration),
            Box::new(m20261209_000015_scoring_roles::Migration),
            Box::new(m20261210_000016_scoring_open_rows::Migration),
            Box::new(m20261221_000017_insight_tenant_id::Migration),
            Box::new(m20261224_000018_tenant_without_default::Migration),
        ]
    }
}

/// Apply every pending migration. A migration that stamps rows with the
/// install tenant reads it from here.
pub(crate) async fn migrate(
    db: &DatabaseConnection,
    install_tenant: Option<Uuid>,
) -> Result<(), DbErr> {
    name_the_first_migration(db).await?;

    INSTALL_TENANT
        .scope(install_tenant, Migrator::up(db, None))
        .await
}

fn install_tenant() -> Option<Uuid> {
    INSTALL_TENANT.try_with(|tenant| *tenant).ok().flatten()
}

/// SAFETY: an installation that ran the build before the migrations named
/// themselves holds a row this code no longer knows, and sea-orm refuses to
/// run at all against a ledger naming a migration it cannot find - so the
/// service would not start and the deploy would roll back. Renaming the row
/// says what is already true: that migration is the one whose tables are
/// there. Nothing is applied here, and a ledger that never held the old name
/// is left alone.
pub(crate) async fn name_the_first_migration(db: &DatabaseConnection) -> Result<(), DbErr> {
    if !SchemaManager::new(db).has_table(LEDGER).await? {
        return Ok(());
    }

    let backend = sea_orm::ConnectionTrait::get_database_backend(db);
    let held = Statement::from_sql_and_values(backend, holds(), [UNNAMED.into(), FIRST.into()]);
    let rows = sea_orm::ConnectionTrait::query_all_raw(db, held).await?;

    let mut names = Vec::with_capacity(rows.len());
    for row in &rows {
        names.push(row.try_get::<String>("", "version")?);
    }
    if !needs_naming(&names) {
        return Ok(());
    }

    let rename =
        Statement::from_sql_and_values(backend, RENAME_FIRST, [FIRST.into(), UNNAMED.into()]);
    sea_orm::ConnectionTrait::execute_raw(db, rename).await?;
    tracing::info!(
        from = UNNAMED,
        to = FIRST,
        "named the first migration in a ledger written before the names"
    );

    Ok(())
}

fn needs_naming(held: &[String]) -> bool {
    held.iter().any(|name| name == UNNAMED) && !held.iter().any(|name| name == FIRST)
}

fn holds() -> &'static str {
    "SELECT version FROM seaql_migrations WHERE version IN (?, ?)"
}

const RENAME_FIRST: &str = "UPDATE seaql_migrations SET version = ? WHERE version = ?";

/// One statement per call is all the `MySQL` wire protocol takes, so a script
/// is applied a statement at a time.
async fn apply_sql(manager: &SchemaManager<'_>, script: &str) -> Result<(), DbErr> {
    let db = manager.get_connection();
    for statement in statements(script) {
        db.execute_unprepared(&statement).await?;
    }

    Ok(())
}

fn statements(script: &str) -> Vec<String> {
    let bare: String = script
        .lines()
        .map(|line| match line.split_once("--") {
            Some((before, _)) => before,
            None => line,
        })
        .collect::<Vec<_>>()
        .join("\n");

    bare.split(';')
        .map(str::trim)
        .filter(|statement| !statement.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod ledger_tests {
    use super::{FIRST, LEDGER, RENAME_FIRST, UNNAMED, holds, needs_naming};

    #[test]
    fn a_ledger_written_before_the_names_needs_its_first_migration_named() {
        assert!(needs_naming(&[UNNAMED.to_owned()]));
    }

    #[test]
    fn a_ledger_that_already_names_it_is_left_alone() {
        let held = [FIRST.to_owned(), "m20260916_000002_datasets".to_owned()];

        assert!(!needs_naming(&held));
    }

    #[test]
    fn a_ledger_holding_both_names_is_left_alone() {
        assert!(!needs_naming(&[UNNAMED.to_owned(), FIRST.to_owned()]));
    }

    #[test]
    fn a_ledger_with_neither_name_is_left_alone() {
        assert!(!needs_naming(&[]));
        assert!(!needs_naming(&["m20260916_000002_datasets".to_owned()]));
    }

    #[test]
    fn the_rename_names_one_row_and_nothing_more() {
        assert!(RENAME_FIRST.starts_with("UPDATE seaql_migrations SET version = ?"));
        assert!(RENAME_FIRST.ends_with("WHERE version = ?"));
        assert!(!RENAME_FIRST.contains("DELETE"), "{RENAME_FIRST}");
    }

    #[test]
    fn the_ledger_is_read_by_the_two_names_it_might_hold() {
        assert!(holds().contains(&format!("FROM {LEDGER}")));
        assert!(holds().contains("version IN (?, ?)"));
    }
}

mod m20260907_000001_definitions {
    use super::{DbErr, MigrationName, MigrationTrait, SchemaManager, apply_sql};

    pub struct Migration;

    impl MigrationName for Migration {
        fn name(&self) -> &'static str {
            "m20260907_000001_definitions"
        }
    }

    #[async_trait::async_trait]
    impl MigrationTrait for Migration {
        async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            apply_sql(manager, include_str!("sql/001_definitions.sql")).await
        }

        async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
            Err(DbErr::Custom(
                "dropping the definitions would destroy every dashboard".to_owned(),
            ))
        }
    }
}

mod m20260916_000002_datasets {
    use super::{DbErr, MigrationName, MigrationTrait, SchemaManager, apply_sql};

    pub struct Migration;

    impl MigrationName for Migration {
        fn name(&self) -> &'static str {
            "m20260916_000002_datasets"
        }
    }

    #[async_trait::async_trait]
    impl MigrationTrait for Migration {
        async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            apply_sql(manager, include_str!("sql/002_datasets.sql")).await
        }

        async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
            Err(DbErr::Custom(
                "dropping the datasets would orphan every record they hold".to_owned(),
            ))
        }
    }
}

mod m20260924_000003_folders {
    use super::{DbErr, MigrationName, MigrationTrait, SchemaManager, apply_sql};

    pub struct Migration;

    impl MigrationName for Migration {
        fn name(&self) -> &'static str {
            "m20260924_000003_folders"
        }
    }

    #[async_trait::async_trait]
    impl MigrationTrait for Migration {
        async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            apply_sql(manager, include_str!("sql/003_folders.sql")).await
        }

        async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
            Err(DbErr::Custom(
                "dropping the folders would unfile every dashboard".to_owned(),
            ))
        }
    }
}

mod m20260928_000004_tags {
    use super::{DbErr, MigrationName, MigrationTrait, SchemaManager, apply_sql};

    pub struct Migration;

    impl MigrationName for Migration {
        fn name(&self) -> &'static str {
            "m20260928_000004_tags"
        }
    }

    #[async_trait::async_trait]
    impl MigrationTrait for Migration {
        async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            apply_sql(manager, include_str!("sql/004_tags.sql")).await
        }

        async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
            Err(DbErr::Custom(
                "dropping the tags would untag every dashboard".to_owned(),
            ))
        }
    }
}

mod m20260928_000005_pins {
    use super::{DbErr, MigrationName, MigrationTrait, SchemaManager, apply_sql};

    pub struct Migration;

    impl MigrationName for Migration {
        fn name(&self) -> &'static str {
            "m20260928_000005_pins"
        }
    }

    #[async_trait::async_trait]
    impl MigrationTrait for Migration {
        async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            apply_sql(manager, include_str!("sql/005_pins.sql")).await
        }

        async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
            Err(DbErr::Custom(
                "dropping the pins would empty every pinned list".to_owned(),
            ))
        }
    }
}

mod m20260928_000006_alerts {
    use super::{DbErr, MigrationName, MigrationTrait, SchemaManager, apply_sql};

    pub struct Migration;

    impl MigrationName for Migration {
        fn name(&self) -> &'static str {
            "m20260928_000006_alerts"
        }
    }

    #[async_trait::async_trait]
    impl MigrationTrait for Migration {
        async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            apply_sql(manager, include_str!("sql/006_alerts.sql")).await
        }

        async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
            Err(DbErr::Custom(
                "dropping the alerts would lose every rule and what it saw".to_owned(),
            ))
        }
    }
}

mod m20261014_000007_alert_conditions;

pub(crate) mod m20261021_000009_definition_ids;

mod m20261021_000011_dashboard_ownership;

mod m20261021_000010_alert_metric_name;

mod m20261026_000012_folders_lock;

mod m20261124_000013_personal_metrics;

mod m20261128_000014_scoring;
mod m20261209_000015_scoring_roles;
mod m20261210_000016_scoring_open_rows;
mod m20261221_000017_insight_tenant_id;
mod m20261224_000018_tenant_without_default;

#[cfg(test)]
mod scratch;

mod m20261015_000008_alert_context_columns {
    use super::{DbErr, MigrationName, MigrationTrait, SchemaManager, apply_sql};

    pub struct Migration;

    impl MigrationName for Migration {
        fn name(&self) -> &'static str {
            "m20261015_000008_alert_context_columns"
        }
    }

    #[async_trait::async_trait]
    impl MigrationTrait for Migration {
        async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            apply_sql(manager, include_str!("sql/008_alert_context_columns.sql")).await
        }

        async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
            Err(DbErr::Custom(
                "dropping the context columns would lose what every rule asked to show".to_owned(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_script_creates_a_table_per_kind_keyed_by_name() {
        let script = include_str!("sql/001_definitions.sql");

        for table in ["metrics", "widgets", "dashboards"] {
            assert!(
                script.contains(&format!("CREATE TABLE IF NOT EXISTS {table}")),
                "{table} is missing from the script"
            );
        }
        assert_eq!(
            script
                .matches("name VARCHAR(128) NOT NULL PRIMARY KEY")
                .count(),
            3
        );
        assert!(!script.contains("ReplacingMergeTree"));
    }

    #[test]
    fn every_migration_names_itself_and_no_two_names_are_the_same() {
        use sea_orm_migration::MigratorTrait as _;

        let migrations = super::Migrator::migrations();
        let names: Vec<&str> = migrations
            .iter()
            .map(|migration| migration.name())
            .collect();

        assert_eq!(
            names,
            [
                "m20260907_000001_definitions",
                "m20260916_000002_datasets",
                "m20260924_000003_folders",
                "m20260928_000004_tags",
                "m20260928_000005_pins",
                "m20260928_000006_alerts",
                "m20261014_000007_alert_conditions",
                "m20261015_000008_alert_context_columns",
                "m20261021_000009_definition_ids",
                "m20261021_000010_alert_metric_name",
                "m20261021_000011_dashboard_ownership",
                "m20261026_000012_folders_lock",
                "m20261124_000013_personal_metrics",
                "m20261128_000014_scoring",
                "m20261209_000015_scoring_roles",
                "m20261210_000016_scoring_open_rows",
                "m20261221_000017_insight_tenant_id",
                "m20261224_000018_tenant_without_default",
            ],
            "a migration's name is the ledger's key, so it is written down here"
        );
    }

    #[test]
    fn every_script_splits_into_whole_statements() {
        let scripts = [
            (
                "001_definitions.sql",
                include_str!("sql/001_definitions.sql"),
                3,
            ),
            ("002_datasets.sql", include_str!("sql/002_datasets.sql"), 1),
            ("003_folders.sql", include_str!("sql/003_folders.sql"), 2),
            ("004_tags.sql", include_str!("sql/004_tags.sql"), 4),
            ("005_pins.sql", include_str!("sql/005_pins.sql"), 3),
            ("006_alerts.sql", include_str!("sql/006_alerts.sql"), 2),
            (
                "008_alert_context_columns.sql",
                include_str!("sql/008_alert_context_columns.sql"),
                2,
            ),
        ];

        for (named, script, expected) in scripts {
            let statements = super::statements(script);

            assert_eq!(
                statements.len(),
                expected,
                "{named} should hold {expected} statements: {statements:#?}"
            );
            for statement in &statements {
                assert!(
                    !statement.contains(['\'', '"', '`']),
                    "{named} quotes something, and the `;` split cannot see inside a quote: {statement}"
                );
                let whole = if statement.starts_with("ALTER TABLE") {
                    statement.ends_with("ON DELETE SET NULL")
                        || statement.ends_with("AFTER rule_condition")
                } else if statement.starts_with("INSERT IGNORE INTO") {
                    statement.ends_with(')')
                } else {
                    statement.starts_with("CREATE TABLE IF NOT EXISTS")
                        && (statement.ends_with(')')
                            || statement.contains("COLLATE=utf8mb4_unicode_ci"))
                };
                assert!(
                    whole,
                    "{named} holds a statement that is not a whole one: {statement}"
                );
            }
        }
    }

    #[test]
    fn a_dataset_row_carries_its_state_and_the_table_holding_its_records() {
        let script = include_str!("sql/002_datasets.sql");

        assert!(
            script.contains("CREATE TABLE IF NOT EXISTS datasets"),
            "{script}"
        );
        for column in [
            "name VARCHAR(128) NOT NULL PRIMARY KEY",
            "body JSON NOT NULL",
            "state VARCHAR(16) NOT NULL",
            "physical_table VARCHAR(128) NULL",
            "operation VARCHAR(16) NULL",
            "operation_token VARCHAR(64) NULL",
            "lease_until DATETIME(6) NULL",
        ] {
            assert!(
                script.contains(column),
                "{column} is missing from the script"
            );
        }
    }

    #[test]
    fn a_folder_is_a_row_of_its_own_and_a_dashboard_names_it_beside_its_body() {
        let script = include_str!("sql/003_folders.sql");

        for part in [
            "CREATE TABLE IF NOT EXISTS folders",
            "id CHAR(36) NOT NULL PRIMARY KEY",
            "name VARCHAR(64) NOT NULL",
            "UNIQUE KEY folders_name (name)",
            "ALTER TABLE dashboards",
            "ADD COLUMN IF NOT EXISTS folder_id CHAR(36) NULL",
            "REFERENCES folders (id) ON DELETE SET NULL",
        ] {
            assert!(script.contains(part), "{part} is missing from the script");
        }
    }

    #[test]
    fn a_tag_is_a_row_of_its_own_and_a_dashboard_links_it_by_name() {
        let script = include_str!("sql/004_tags.sql");

        for part in [
            "CREATE TABLE IF NOT EXISTS tags",
            "id CHAR(36) NOT NULL PRIMARY KEY",
            "name VARCHAR(32) NOT NULL COLLATE utf8mb4_uca1400_as_ci",
            "UNIQUE KEY tags_name (name)",
            "CREATE TABLE IF NOT EXISTS dashboard_tags",
            "PRIMARY KEY (dashboard, tag_id)",
            "REFERENCES dashboards (name) ON DELETE CASCADE",
            "REFERENCES tags (id) ON DELETE CASCADE",
            "CREATE TABLE IF NOT EXISTS tags_lock",
            "INSERT IGNORE INTO tags_lock (id) VALUES (1)",
        ] {
            assert!(script.contains(part), "{part} is missing from the script");
        }
    }

    #[test]
    fn a_pin_is_a_row_per_person_and_dashboard_that_goes_with_the_dashboard() {
        let script = include_str!("sql/005_pins.sql");

        for part in [
            "CREATE TABLE IF NOT EXISTS dashboard_pins",
            "person CHAR(36) NOT NULL",
            "dashboard VARCHAR(128) NOT NULL",
            "pinned_at DATETIME(6) NOT NULL",
            "PRIMARY KEY (person, dashboard)",
            "REFERENCES dashboards (name) ON DELETE CASCADE",
            "CREATE TABLE IF NOT EXISTS pins_lock",
            "INSERT IGNORE INTO pins_lock (id) VALUES (1)",
        ] {
            assert!(script.contains(part), "{part} is missing from the script");
        }
    }
}
