use uuid::Uuid;

use super::{NO_INSTALL_TENANT, REFERENCES, TABLES, TENANT, rekey, steps};

const TENANT_ID: Uuid = Uuid::from_u128(0x0123_4567_89ab_4cde_8f01_2345_6789_abcd);

fn position(steps: &[String], part: &str) -> usize {
    steps
        .iter()
        .position(|step| step.contains(part))
        .unwrap_or_else(|| panic!("no step holds {part:?}"))
}

#[test]
fn every_table_takes_the_install_tenant_first_with_its_hex_as_the_default() {
    for table in &TABLES {
        let statement = rekey(table, "X'0123456789ab4cde8f0123456789abcd'");

        assert!(
            statement.contains(&format!(
                "ADD COLUMN IF NOT EXISTS {TENANT} BINARY(16) NOT NULL DEFAULT X'0123456789ab4cde8f0123456789abcd' FIRST"
            )),
            "{statement}"
        );
    }
    assert!(
        steps(TENANT_ID)
            .iter()
            .any(|step| step.contains("DEFAULT X'0123456789ab4cde8f0123456789abcd'")),
        "the default is the install tenant"
    );
}

#[test]
fn every_primary_and_secondary_key_starts_with_the_tenant() {
    for table in &TABLES {
        let statement = rekey(table, "X'00'");

        assert!(
            statement.contains(&format!("ADD PRIMARY KEY ({TENANT}, ")),
            "{statement}"
        );
        for key in table.keys {
            let kind = if key.unique { "UNIQUE INDEX" } else { "INDEX" };
            assert!(
                statement.contains(&format!("ADD {kind} {} ({TENANT}, ", key.name)),
                "{}: {statement}",
                key.name
            );
            assert!(
                statement.find(&format!("DROP INDEX IF EXISTS {}", key.name))
                    < statement.find(&format!("ADD {kind} {}", key.name)),
                "{}: the old key goes before the new one comes",
                key.name
            );
        }
    }
}

#[test]
fn every_reference_is_dropped_before_the_keys_change_and_comes_back_by_tenant() {
    let steps = steps(TENANT_ID);
    let first_rekey = position(&steps, "ADD PRIMARY KEY");
    let last_rekey = steps
        .iter()
        .rposition(|step| step.contains("ADD PRIMARY KEY"))
        .unwrap_or_else(|| panic!("no rekey"));

    for reference in &REFERENCES {
        let dropped = position(
            &steps,
            &format!("DROP FOREIGN KEY IF EXISTS {}", reference.name),
        );
        let added = position(
            &steps,
            &format!(
                "ADD CONSTRAINT {} FOREIGN KEY IF NOT EXISTS ({TENANT}, {}) REFERENCES {} ({TENANT}, id) ON DELETE CASCADE",
                reference.name, reference.column, reference.parent
            ),
        );

        assert!(dropped < first_rekey, "{}", reference.name);
        assert!(added > last_rekey, "{}", reference.name);
    }
}

#[test]
fn the_folder_reference_of_a_dashboard_goes_and_does_not_come_back() {
    let steps = steps(TENANT_ID);

    assert!(
        position(&steps, "DROP FOREIGN KEY IF EXISTS dashboards_folder")
            < position(&steps, "DROP INDEX IF EXISTS dashboards_folder")
    );
    assert!(
        !steps
            .iter()
            .any(|step| step.contains("ADD CONSTRAINT dashboards_folder")),
        "a reference that sets the tenant to NULL cannot be kept"
    );
}

#[test]
fn every_table_is_rekeyed_once() {
    let mut names: Vec<&str> = TABLES.iter().map(|table| table.name).collect();
    names.sort_unstable();
    names.dedup();

    assert_eq!(names.len(), TABLES.len());
    for reference in &REFERENCES {
        assert!(names.contains(&reference.table), "{}", reference.table);
        assert!(names.contains(&reference.parent), "{}", reference.parent);
    }
}

#[test]
fn a_missing_install_tenant_names_the_setting() {
    assert!(
        NO_INSTALL_TENANT.contains("gears.insight-v3-core.config.tenant_id"),
        "{NO_INSTALL_TENANT}"
    );
}
