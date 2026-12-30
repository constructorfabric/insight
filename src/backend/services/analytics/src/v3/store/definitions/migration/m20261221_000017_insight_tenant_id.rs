use sea_orm::DbErr;
use sea_orm_migration::prelude::*;
use uuid::Uuid;

const TENANT: &str = "insight_tenant_id";

#[derive(Debug)]
struct Key {
    name: &'static str,
    unique: bool,
    columns: &'static [&'static str],
}

#[derive(Debug)]
struct Table {
    name: &'static str,
    primary: &'static [&'static str],
    keys: &'static [Key],
}

#[derive(Debug)]
struct Reference {
    table: &'static str,
    name: &'static str,
    column: &'static str,
    parent: &'static str,
}

const fn key(name: &'static str, columns: &'static [&'static str]) -> Key {
    Key {
        name,
        unique: false,
        columns,
    }
}

const fn unique(name: &'static str, columns: &'static [&'static str]) -> Key {
    Key {
        name,
        unique: true,
        columns,
    }
}

const TABLES: [Table; 22] = [
    Table {
        name: "metrics",
        primary: &["id"],
        keys: &[key("metrics_name", &["name"])],
    },
    Table {
        name: "widgets",
        primary: &["id"],
        keys: &[key("widgets_name", &["name"])],
    },
    Table {
        name: "dashboards",
        primary: &["id"],
        keys: &[
            key("dashboards_name", &["name"]),
            key("dashboards_owner", &["owner_person_id"]),
        ],
    },
    Table {
        name: "datasets",
        primary: &["name"],
        keys: &[],
    },
    Table {
        name: "folders",
        primary: &["id"],
        keys: &[key("folders_owner", &["owner_person_id"])],
    },
    Table {
        name: "tags",
        primary: &["id"],
        keys: &[unique("tags_owner_name", &["owner_scope", "name"])],
    },
    Table {
        name: "dashboard_tags",
        primary: &["dashboard", "tag_id"],
        keys: &[key("dashboard_tags_tag", &["tag_id"])],
    },
    Table {
        name: "dashboard_pins",
        primary: &["person", "dashboard"],
        keys: &[key("dashboard_pins_dashboard", &["dashboard"])],
    },
    Table {
        name: "dashboard_grants",
        primary: &["dashboard", "grantee"],
        keys: &[key("dashboard_grants_grantee", &["grantee", "dashboard"])],
    },
    Table {
        name: "folder_grants",
        primary: &["folder_id", "grantee"],
        keys: &[key("folder_grants_grantee", &["grantee", "folder_id"])],
    },
    Table {
        name: "folder_entries",
        primary: &["folder_id", "dashboard"],
        keys: &[key("folder_entries_dashboard", &["dashboard"])],
    },
    Table {
        name: "metric_grants",
        primary: &["metric", "grantee"],
        keys: &[key("metric_grants_grantee", &["grantee", "metric"])],
    },
    Table {
        name: "tags_lock",
        primary: &["id"],
        keys: &[],
    },
    Table {
        name: "pins_lock",
        primary: &["id"],
        keys: &[],
    },
    Table {
        name: "folders_lock",
        primary: &["id"],
        keys: &[],
    },
    Table {
        name: "alert_rules",
        primary: &["id"],
        keys: &[],
    },
    Table {
        name: "alert_notifications",
        primary: &["id"],
        keys: &[key(
            "alert_notifications_by_rule",
            &["rule_id", "created_at"],
        )],
    },
    Table {
        name: "scoring_role",
        primary: &["id"],
        keys: &[unique("scoring_role_name", &["name"])],
    },
    Table {
        name: "scoring_formula_version",
        primary: &["id"],
        keys: &[unique(
            "scoring_formula_role_version",
            &["role_id", "version"],
        )],
    },
    Table {
        name: "scoring_person_role",
        primary: &["id"],
        keys: &[
            key(
                "scoring_person_role_person",
                &["person_id", "kind", "valid_to"],
            ),
            key("scoring_person_role_open", &["valid_to"]),
        ],
    },
    Table {
        name: "scoring_main_role_rule",
        primary: &["id"],
        keys: &[],
    },
    Table {
        name: "scoring_role_run",
        primary: &["id"],
        keys: &[key("scoring_role_run_created", &["created_at", "id"])],
    },
];

const REFERENCES: [Reference; 8] = [
    Reference {
        table: "dashboard_tags",
        name: "dashboard_tags_dashboard",
        column: "dashboard",
        parent: "dashboards",
    },
    Reference {
        table: "dashboard_tags",
        name: "dashboard_tags_tag",
        column: "tag_id",
        parent: "tags",
    },
    Reference {
        table: "dashboard_pins",
        name: "dashboard_pins_dashboard",
        column: "dashboard",
        parent: "dashboards",
    },
    Reference {
        table: "dashboard_grants",
        name: "dashboard_grants_dashboard",
        column: "dashboard",
        parent: "dashboards",
    },
    Reference {
        table: "folder_grants",
        name: "folder_grants_folder",
        column: "folder_id",
        parent: "folders",
    },
    Reference {
        table: "folder_entries",
        name: "folder_entries_folder",
        column: "folder_id",
        parent: "folders",
    },
    Reference {
        table: "folder_entries",
        name: "folder_entries_dashboard",
        column: "dashboard",
        parent: "dashboards",
    },
    Reference {
        table: "metric_grants",
        name: "metric_grants_metric",
        column: "metric",
        parent: "metrics",
    },
];

const DROP_FOLDER_REFERENCE: &str =
    "ALTER TABLE dashboards DROP FOREIGN KEY IF EXISTS dashboards_folder";

const DROP_FOLDER_INDEX: &str = "ALTER TABLE dashboards DROP INDEX IF EXISTS dashboards_folder";

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &'static str {
        "m20261221_000017_insight_tenant_id"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let Some(tenant) = super::install_tenant() else {
            return Err(DbErr::Custom(NO_INSTALL_TENANT.to_owned()));
        };
        let db = manager.get_connection();

        for statement in steps(tenant) {
            db.execute_unprepared(&statement).await?;
        }

        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "dropping the tenant would merge the rows of every tenant".to_owned(),
        ))
    }
}

const NO_INSTALL_TENANT: &str = "the definitions migration needs the install tenant: set gears.insight-v3-core.config.tenant_id. Every existing row takes it";

/// SAFETY: replicas of the previous release still serve while this runs, and
/// they write rows without the tenant. The column takes the install tenant
/// as its default, which also fills every row that is already there.
fn steps(tenant: Uuid) -> Vec<String> {
    let default = format!("X'{}'", tenant.simple());
    let mut steps = Vec::new();

    for reference in &REFERENCES {
        steps.push(format!(
            "ALTER TABLE {} DROP FOREIGN KEY IF EXISTS {}",
            reference.table, reference.name
        ));
    }
    steps.push(DROP_FOLDER_REFERENCE.to_owned());
    steps.push(DROP_FOLDER_INDEX.to_owned());

    for table in &TABLES {
        steps.push(rekey(table, &default));
    }

    for reference in &REFERENCES {
        steps.push(format!(
            "ALTER TABLE {table} ADD CONSTRAINT {name} FOREIGN KEY IF NOT EXISTS \
             ({TENANT}, {column}) REFERENCES {parent} ({TENANT}, id) ON DELETE CASCADE",
            table = reference.table,
            name = reference.name,
            column = reference.column,
            parent = reference.parent,
        ));
    }

    steps
}

fn rekey(table: &Table, default: &str) -> String {
    let mut clauses = vec![
        format!("ADD COLUMN IF NOT EXISTS {TENANT} BINARY(16) NOT NULL DEFAULT {default} FIRST"),
        "DROP PRIMARY KEY".to_owned(),
        format!("ADD PRIMARY KEY ({})", tenant_first(table.primary)),
    ];
    for key in table.keys {
        let kind = if key.unique { "UNIQUE INDEX" } else { "INDEX" };
        clauses.push(format!("DROP INDEX IF EXISTS {}", key.name));
        clauses.push(format!(
            "ADD {kind} {} ({})",
            key.name,
            tenant_first(key.columns)
        ));
    }

    format!("ALTER TABLE {} {}", table.name, clauses.join(", "))
}

pub(super) fn tables() -> impl Iterator<Item = &'static str> {
    TABLES.iter().map(|table| table.name)
}

fn tenant_first(columns: &[&str]) -> String {
    std::iter::once(TENANT)
        .chain(columns.iter().copied())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
#[path = "m20261221_000017_insight_tenant_id/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "m20261221_000017_insight_tenant_id/live_tests.rs"]
mod live_tests;
