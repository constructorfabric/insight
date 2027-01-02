use sea_orm::DbErr;
use sea_orm_migration::prelude::*;

use crate::v3::domain::scoring::{
    IC_FORMULA_ID, IC_ROLE_ID, MANAGER_FORMULA_ID, MANAGER_ROLE_ID, SEED_RULE_ID, default_formula,
    manager_formula,
};

const CREATED_BY: &str = "00000000-0000-0000-0000-000000000000";

pub struct Migration;

impl MigrationName for Migration {
    fn name(&self) -> &'static str {
        "m20261209_000015_scoring_roles"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        for step in statements()? {
            db.execute_unprepared(&step).await?;
        }
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "dropping the role tables would erase published scores".to_owned(),
        ))
    }
}

fn statements() -> Result<Vec<String>, DbErr> {
    let ic_formula = json_literal(&default_formula())?;
    let manager_formula = json_literal(&manager_formula())?;
    Ok(vec![
        "CREATE TABLE IF NOT EXISTS scoring_role (
    id CHAR(36) NOT NULL,
    name VARCHAR(80) NOT NULL,
    formula_id CHAR(36) NULL,
    PRIMARY KEY (id),
    UNIQUE KEY scoring_role_name (name)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci"
            .to_owned(),
        "CREATE TABLE IF NOT EXISTS scoring_formula_version (
    id CHAR(36) NOT NULL,
    role_id CHAR(36) NOT NULL,
    version BIGINT UNSIGNED NOT NULL,
    document JSON NOT NULL,
    created_by CHAR(36) NOT NULL,
    created_at DATETIME(6) NOT NULL,
    PRIMARY KEY (id),
    UNIQUE KEY scoring_formula_role_version (role_id, version)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci"
            .to_owned(),
        "CREATE TABLE IF NOT EXISTS scoring_person_role (
    id CHAR(36) NOT NULL,
    person_id CHAR(36) NOT NULL,
    role_id CHAR(36) NULL,
    kind VARCHAR(16) NOT NULL,
    source VARCHAR(16) NOT NULL,
    valid_from DATE NULL,
    valid_to DATE NULL,
    PRIMARY KEY (id),
    KEY scoring_person_role_person (person_id, kind, valid_to)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci"
            .to_owned(),
        "CREATE TABLE IF NOT EXISTS scoring_main_role_rule (
    id CHAR(36) NOT NULL,
    source VARCHAR(64) NULL,
    field_name VARCHAR(64) NULL,
    cases JSON NOT NULL,
    default_role_id CHAR(36) NULL,
    PRIMARY KEY (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci"
            .to_owned(),
        "CREATE TABLE IF NOT EXISTS scoring_role_run (
    id CHAR(36) NOT NULL,
    document JSON NOT NULL,
    created_by CHAR(36) NOT NULL,
    created_at DATETIME(6) NOT NULL,
    PRIMARY KEY (id),
    KEY scoring_role_run_created (created_at, id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci"
            .to_owned(),
        format!(
            "INSERT INTO scoring_role (id, name, formula_id)
             SELECT '{ic}', 'IC', '{ic_formula}' FROM DUAL
             WHERE NOT EXISTS (SELECT 1 FROM scoring_role WHERE id = '{ic}')",
            ic = IC_ROLE_ID,
            ic_formula = IC_FORMULA_ID,
        ),
        format!(
            "INSERT INTO scoring_role (id, name, formula_id)
             SELECT '{manager}', 'Manager', '{formula}' FROM DUAL
             WHERE NOT EXISTS (SELECT 1 FROM scoring_role WHERE id = '{manager}')",
            manager = MANAGER_ROLE_ID,
            formula = MANAGER_FORMULA_ID,
        ),
        format!(
            "INSERT INTO scoring_formula_version (id, role_id, version, document, created_by, created_at)
             SELECT '{id}', '{role}', 1, '{document}', '{by}', '2026-01-01 00:00:00.000000' FROM DUAL
             WHERE NOT EXISTS (SELECT 1 FROM scoring_formula_version WHERE role_id = '{role}')",
            id = IC_FORMULA_ID,
            role = IC_ROLE_ID,
            document = ic_formula,
            by = CREATED_BY,
        ),
        format!(
            "INSERT INTO scoring_formula_version (id, role_id, version, document, created_by, created_at)
             SELECT '{id}', '{role}', 1, '{document}', '{by}', '2026-01-01 00:00:00.000000' FROM DUAL
             WHERE NOT EXISTS (SELECT 1 FROM scoring_formula_version WHERE role_id = '{role}')",
            id = MANAGER_FORMULA_ID,
            role = MANAGER_ROLE_ID,
            document = manager_formula,
            by = CREATED_BY,
        ),
        format!(
            "INSERT INTO scoring_main_role_rule (id, source, field_name, cases, default_role_id)
             SELECT '{id}', NULL, NULL, '[]', '{default_role}' FROM DUAL
             WHERE NOT EXISTS (SELECT 1 FROM scoring_main_role_rule)",
            id = SEED_RULE_ID,
            default_role = IC_ROLE_ID,
        ),
        "DROP TABLE IF EXISTS scoring_config_version".to_owned(),
        "DROP TABLE IF EXISTS scoring_run".to_owned(),
    ])
}

fn json_literal(value: &impl serde::Serialize) -> Result<String, DbErr> {
    let encoded = serde_json::to_string(value)
        .map_err(|error| DbErr::Custom(format!("the seed formula does not encode: {error}")))?;
    Ok(encoded.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::statements;
    use crate::v3::domain::scoring::{IC_ROLE_ID, MANAGER_ROLE_ID};

    #[test]
    fn the_migration_creates_the_role_tables_and_drops_the_old_ones() {
        let sql = statements()
            .unwrap_or_else(|error| panic!("the seed encodes: {error}"))
            .join("\n");
        for table in [
            "scoring_role",
            "scoring_formula_version",
            "scoring_person_role",
            "scoring_main_role_rule",
            "scoring_role_run",
        ] {
            assert!(sql.contains(table), "{table}");
        }
        assert!(sql.contains("DROP TABLE IF EXISTS scoring_config_version"));
        assert!(sql.contains("DROP TABLE IF EXISTS scoring_run"));
        assert!(sql.contains(&IC_ROLE_ID.to_string()));
        assert!(sql.contains(&MANAGER_ROLE_ID.to_string()));
        assert!(sql.contains("WHERE NOT EXISTS"));
    }
}
