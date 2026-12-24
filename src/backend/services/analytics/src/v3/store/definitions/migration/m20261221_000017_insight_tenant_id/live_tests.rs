use sea_orm::{ConnectionTrait as _, Database, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::MigratorTrait as _;
use uuid::Uuid;

use super::super::{Migrator, migrate};

type R = Result<(), Box<dyn std::error::Error>>;

const URL_VAR: &str = "INTEGRATION_TESTS_V3_MARIADB_URL";

const TENANT_A: Uuid = Uuid::from_u128(0xa000_0000_0000_4000_8000_0000_0000_0001);

const TENANT_B: Uuid = Uuid::from_u128(0xb000_0000_0000_4000_8000_0000_0000_0002);

const BEFORE_THE_TENANT: u32 = 16;

const LEDGER: &str = "seaql_migrations";

const CHILDREN: [&str; 6] = [
    "dashboard_tags",
    "dashboard_pins",
    "dashboard_grants",
    "folder_grants",
    "folder_entries",
    "metric_grants",
];

#[tokio::test]
async fn an_upgrade_keeps_every_row_stamps_it_with_the_install_tenant_and_keys_every_table_by_it()
-> R {
    let Some(scratch) = Scratch::create("upgrade").await? else {
        return Ok(());
    };

    let result = async {
        let db = &scratch.db;
        Migrator::up(db, Some(BEFORE_THE_TENANT)).await?;
        insert_definitions(db, None).await?;
        let tables = tables(db).await?;
        let mut before = Vec::new();
        for table in &tables {
            before.push(count(db, &format!("SELECT COUNT(*) FROM {table}")).await?);
        }

        for _ in 0..2 {
            migrate(db, Some(TENANT_A)).await?;
        }

        for (table, rows) in tables.iter().zip(before) {
            assert!(rows > 0 || is_empty_by_design(table), "{table} holds rows");
            assert_eq!(
                count(db, &format!("SELECT COUNT(*) FROM {table}")).await?,
                rows,
                "{table} keeps every row"
            );
            assert_eq!(
                count(
                    db,
                    &format!(
                        "SELECT COUNT(*) FROM {table} WHERE insight_tenant_id = {}",
                        hex(TENANT_A)
                    )
                )
                .await?,
                rows,
                "{table} stamps every row with the install tenant"
            );
        }
        assert_every_key_starts_with_the_tenant(db, &tables).await
    }
    .await;

    scratch.drop().await?;
    result
}

#[tokio::test]
async fn an_upgrade_without_the_install_tenant_is_refused_and_changes_nothing() -> R {
    let Some(scratch) = Scratch::create("refused").await? else {
        return Ok(());
    };

    let result = async {
        let db = &scratch.db;
        Migrator::up(db, Some(BEFORE_THE_TENANT)).await?;
        insert_definitions(db, None).await?;

        let refused = migrate(db, None).await;

        let Err(error) = refused else {
            panic!("an upgrade without the install tenant must be refused");
        };
        assert!(error.to_string().contains("tenant_id"), "{error}");
        assert_eq!(
            count(
                db,
                "SELECT COUNT(*) FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = DATABASE() AND COLUMN_NAME = 'insight_tenant_id'"
            )
            .await?,
            0,
            "no table takes the column"
        );
        assert_eq!(
            count(
                db,
                &format!("SELECT COUNT(*) FROM {LEDGER} WHERE version = 'm20261221_000017_insight_tenant_id'")
            )
            .await?,
            0,
            "the ledger does not record the migration"
        );
        Ok(())
    }
    .await;

    scratch.drop().await?;
    result
}

#[tokio::test]
async fn two_tenants_hold_the_same_keys_and_a_delete_in_one_leaves_the_other_whole() -> R {
    let Some(scratch) = Scratch::create("tenants").await? else {
        return Ok(());
    };

    let result = async {
        let db = &scratch.db;
        migrate(db, Some(TENANT_A)).await?;
        insert_definitions(db, Some(TENANT_A)).await?;
        insert_definitions(db, Some(TENANT_B)).await?;
        run(
            db,
            &format!(
                "INSERT INTO dashboards (insight_tenant_id, id, name, body, updated_at) \
                 VALUES ({}, 'only_in_a', 'Only in A', '{{}}', UTC_TIMESTAMP(6))",
                hex(TENANT_A)
            ),
        )
        .await?;
        run(
            db,
            &format!(
                "INSERT INTO scoring_role (insight_tenant_id, id, name, formula_id) \
                 SELECT {}, id, name, formula_id FROM scoring_role WHERE insight_tenant_id = {}",
                hex(TENANT_B),
                hex(TENANT_A)
            ),
        )
        .await?;

        let crossing = run(
            db,
            &format!(
                "INSERT INTO dashboard_grants (insight_tenant_id, dashboard, grantee, level, granted_by, created_at) \
                 VALUES ({}, 'only_in_a', 'everyone', 'view', '{PERSON}', UTC_TIMESTAMP(6))",
                hex(TENANT_B)
            ),
        )
        .await;
        assert!(
            crossing.is_err(),
            "a row of tenant B cannot point at a dashboard of tenant A"
        );

        delete_in_b_keeps_a(db).await
    }
    .await;

    scratch.drop().await?;
    result
}

async fn delete_in_b_keeps_a(db: &DatabaseConnection) -> R {
    run(
        db,
        &format!(
            "DELETE FROM dashboards WHERE insight_tenant_id = {} AND id = 'weekly'",
            hex(TENANT_B)
        ),
    )
    .await?;
    run(
        db,
        &format!(
            "DELETE FROM folders WHERE insight_tenant_id = {} AND id = '{FOLDER}'",
            hex(TENANT_B)
        ),
    )
    .await?;
    run(
        db,
        &format!(
            "DELETE FROM metrics WHERE insight_tenant_id = {} AND id = 'commits'",
            hex(TENANT_B)
        ),
    )
    .await?;

    for table in CHILDREN {
        assert_eq!(
            count(
                db,
                &format!(
                    "SELECT COUNT(*) FROM {table} WHERE insight_tenant_id = {}",
                    hex(TENANT_B)
                )
            )
            .await?,
            0,
            "{table}: the delete in tenant B takes its rows"
        );
        assert_eq!(
            count(
                db,
                &format!(
                    "SELECT COUNT(*) FROM {table} WHERE insight_tenant_id = {}",
                    hex(TENANT_A)
                )
            )
            .await?,
            1,
            "{table}: tenant A keeps its row"
        );
    }
    for table in [
        "dashboards",
        "folders",
        "metrics",
        "tags",
        "datasets",
        "scoring_role",
    ] {
        assert!(
            count(
                db,
                &format!(
                    "SELECT COUNT(*) FROM {table} WHERE insight_tenant_id = {}",
                    hex(TENANT_A)
                )
            )
            .await?
                > 0,
            "{table}: tenant A keeps its rows"
        );
    }
    Ok(())
}

const PERSON: &str = "0193a000-0000-7000-8000-000000000001";

const FOLDER: &str = "0193a000-0000-7000-8000-0000000000f1";

const TAG: &str = "0193a000-0000-7000-8000-0000000000a1";

/// The same ids and names in every tenant. `None` writes the shape before
/// the tenant column.
async fn insert_definitions(db: &DatabaseConnection, tenant: Option<Uuid>) -> R {
    let (column, value) = match tenant {
        Some(tenant) => ("insight_tenant_id, ", format!("{}, ", hex(tenant))),
        None => ("", String::new()),
    };
    let rows = [
        format!(
            "INSERT INTO metrics ({column}id, name, body, updated_at) VALUES ({value}'commits', 'Commits', '{{}}', UTC_TIMESTAMP(6))"
        ),
        format!(
            "INSERT INTO widgets ({column}id, name, body, updated_at) VALUES ({value}'commits_chart', 'Commits', '{{}}', UTC_TIMESTAMP(6))"
        ),
        format!(
            "INSERT INTO dashboards ({column}id, name, body, updated_at, owner_person_id) VALUES ({value}'weekly', 'Weekly', '{{}}', UTC_TIMESTAMP(6), '{PERSON}')"
        ),
        format!(
            "INSERT INTO folders ({column}id, name, created_at, updated_at, owner_person_id) VALUES ({value}'{FOLDER}', 'Team', UTC_TIMESTAMP(6), UTC_TIMESTAMP(6), '{PERSON}')"
        ),
        format!(
            "INSERT INTO tags ({column}id, name, owner_person_id) VALUES ({value}'{TAG}', 'Team', '{PERSON}')"
        ),
        format!(
            "INSERT INTO dashboard_tags ({column}dashboard, tag_id) VALUES ({value}'weekly', '{TAG}')"
        ),
        format!(
            "INSERT INTO dashboard_pins ({column}person, dashboard, pinned_at) VALUES ({value}'{PERSON}', 'weekly', UTC_TIMESTAMP(6))"
        ),
        format!(
            "INSERT INTO dashboard_grants ({column}dashboard, grantee, level, granted_by, created_at) VALUES ({value}'weekly', 'everyone', 'view', '{PERSON}', UTC_TIMESTAMP(6))"
        ),
        format!(
            "INSERT INTO folder_grants ({column}folder_id, grantee, level, granted_by, created_at) VALUES ({value}'{FOLDER}', 'everyone', 'view', '{PERSON}', UTC_TIMESTAMP(6))"
        ),
        format!(
            "INSERT INTO folder_entries ({column}folder_id, dashboard, placed_by, carries, created_at) VALUES ({value}'{FOLDER}', 'weekly', '{PERSON}', TRUE, UTC_TIMESTAMP(6))"
        ),
        format!(
            "INSERT INTO metric_grants ({column}metric, grantee, level, granted_by, created_at) VALUES ({value}'commits', 'everyone', 'view', '{PERSON}', UTC_TIMESTAMP(6))"
        ),
        format!(
            "INSERT INTO datasets ({column}name, body, state, updated_at) VALUES ({value}'deploys', '{{}}', 'ready', UTC_TIMESTAMP(6))"
        ),
    ];
    for row in rows {
        run(db, &row).await?;
    }

    Ok(())
}

fn is_empty_by_design(table: &str) -> bool {
    matches!(
        table,
        "alert_rules" | "alert_notifications" | "scoring_person_role" | "scoring_role_run"
    )
}

async fn assert_every_key_starts_with_the_tenant(db: &DatabaseConnection, tables: &[String]) -> R {
    for table in tables {
        assert_eq!(
            count(
                db,
                &format!(
                    "SELECT COUNT(*) FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = DATABASE() \
                     AND TABLE_NAME = '{table}' AND COLUMN_NAME = 'insight_tenant_id' \
                     AND ORDINAL_POSITION = 1 AND COLUMN_TYPE = 'binary(16)' AND IS_NULLABLE = 'NO'"
                )
            )
            .await?,
            1,
            "{table} holds the tenant first, not null"
        );
        assert_eq!(
            count(
                db,
                &format!(
                    "SELECT COUNT(*) FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = DATABASE() \
                     AND TABLE_NAME = '{table}' AND SEQ_IN_INDEX = 1 AND COLUMN_NAME <> 'insight_tenant_id'"
                )
            )
            .await?,
            0,
            "{table}: every key starts with the tenant"
        );
        assert_eq!(
            count(
                db,
                &format!(
                    "SELECT COUNT(*) FROM information_schema.KEY_COLUMN_USAGE WHERE TABLE_SCHEMA = DATABASE() \
                     AND TABLE_NAME = '{table}' AND REFERENCED_TABLE_NAME IS NOT NULL AND ORDINAL_POSITION = 1 \
                     AND (COLUMN_NAME <> 'insight_tenant_id' OR REFERENCED_COLUMN_NAME <> 'insight_tenant_id')"
                )
            )
            .await?,
            0,
            "{table}: every reference starts with the tenant"
        );
    }
    assert_eq!(
        count(
            db,
            "SELECT COUNT(*) FROM information_schema.REFERENTIAL_CONSTRAINTS WHERE CONSTRAINT_SCHEMA = DATABASE()"
        )
        .await?,
        8,
        "every reference comes back"
    );

    Ok(())
}

async fn tables(db: &DatabaseConnection) -> Result<Vec<String>, sea_orm::DbErr> {
    let rows = db
        .query_all_raw(Statement::from_string(
            DbBackend::MySql,
            format!(
                "SELECT TABLE_NAME AS name FROM information_schema.TABLES \
                 WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME <> '{LEDGER}' ORDER BY TABLE_NAME"
            ),
        ))
        .await?;

    rows.iter()
        .map(|row| row.try_get::<String>("", "name"))
        .collect()
}

async fn count(db: &DatabaseConnection, sql: &str) -> Result<i64, sea_orm::DbErr> {
    let row = db
        .query_one_raw(Statement::from_string(DbBackend::MySql, sql.to_owned()))
        .await?
        .ok_or_else(|| sea_orm::DbErr::Custom(format!("no row: {sql}")))?;

    row.try_get_by_index::<i64>(0)
}

async fn run(db: &DatabaseConnection, sql: &str) -> Result<(), sea_orm::DbErr> {
    db.execute_unprepared(sql).await?;

    Ok(())
}

fn hex(tenant: Uuid) -> String {
    format!("X'{}'", tenant.simple())
}

#[derive(Debug)]
struct Scratch {
    admin: DatabaseConnection,
    db: DatabaseConnection,
    name: String,
}

impl Scratch {
    /// INVARIANT: CI grants the test user only `<database>_*`, so the scratch
    /// database takes the name of the configured one as its prefix.
    async fn create(purpose: &str) -> Result<Option<Self>, Box<dyn std::error::Error>> {
        let url = std::env::var(URL_VAR).unwrap_or_default();
        if url.is_empty() {
            eprintln!("skipping: {URL_VAR} not set");
            return Ok(None);
        }
        let (server, database) = url.rsplit_once('/').ok_or("the database URL has no path")?;
        let name = format!(
            "{database}_t17_{purpose}_{}",
            &Uuid::now_v7().simple().to_string()[24..]
        );

        let admin = Database::connect(&url).await?;
        admin
            .execute_unprepared(&format!("CREATE DATABASE {name}"))
            .await?;
        let db = Database::connect(&format!("{server}/{name}")).await?;

        Ok(Some(Self { admin, db, name }))
    }

    async fn drop(self) -> Result<(), sea_orm::DbErr> {
        self.db.close().await?;
        self.admin
            .execute_unprepared(&format!("DROP DATABASE {}", self.name))
            .await?;

        Ok(())
    }
}
