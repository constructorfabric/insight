use toolkit_security::SecurityContext;

use super::super::Page;
use super::*;
use uuid::Uuid;

type R = Result<(), Box<dyn std::error::Error>>;

const URL_VAR: &str = "INTEGRATION_TESTS_CLICKHOUSE_URL";
const TENANT_A: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00a1);
const TENANT_B: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00b2);
const LEGACY_TABLE: &str = "(id UUID, table_name String, raw_data String, received_at DateTime64(3, 'UTC')) \
     ENGINE = MergeTree ORDER BY (table_name, received_at, id)";
const WRITER_ROLE: &str =
    include_str!("../../../../../../../../ingestion/scripts/bootstrap-db/v3-writer-role.sql");

fn tenant(id: Uuid) -> Tenant {
    Tenant::new(id).unwrap_or_else(|| panic!("the fixture tenant is not nil"))
}

/// A database of its own, and a writer that holds only the grants of the
/// role the deploy gives insight-v3-core.
struct Stand {
    admin: insight_clickhouse::Client,
    tables: DatasetTables,
    database: String,
    writer: String,
}

impl Stand {
    async fn new() -> Result<Option<Self>, Box<dyn std::error::Error>> {
        let url = std::env::var(URL_VAR).unwrap_or_default();
        if url.is_empty() {
            eprintln!("skipping: {URL_VAR} not set");
            return Ok(None);
        }
        let mut config = insight_clickhouse::Config::new(&url, "default");
        if let (Ok(user), Ok(password)) = (
            std::env::var("INTEGRATION_TESTS_CLICKHOUSE_USER"),
            std::env::var("INTEGRATION_TESTS_CLICKHOUSE_PASSWORD"),
        ) && !user.is_empty()
        {
            config = config.with_auth(user, password);
        }
        let admin = insight_clickhouse::Client::new(config.clone());
        let suffix = Uuid::now_v7().simple().to_string();
        let database = format!("heal_{suffix}");
        let role = format!("heal_rw_{suffix}");
        let writer = format!("heal_w_{suffix}");
        let password = Uuid::new_v4().simple().to_string();
        admin
            .system_query(&format!("CREATE DATABASE {database}"))
            .execute()
            .await?;
        for statement in role_statements(&database, &role) {
            admin.system_query(&statement).execute().await?;
        }
        admin
            .system_query(&format!(
                "CREATE USER {writer} IDENTIFIED WITH sha256_password BY '{password}'"
            ))
            .execute()
            .await?;
        admin
            .system_query(&format!("GRANT {role} TO {writer}"))
            .execute()
            .await?;

        config.database.clone_from(&database);
        let tables = DatasetTables::new(insight_clickhouse::Client::new(
            config.with_auth(writer.clone(), password),
        ));
        Ok(Some(Self {
            admin,
            tables,
            database,
            writer,
        }))
    }

    fn with_heal_range_rows(mut self, rows: u64) -> Self {
        self.tables = self.tables.with_heal_range_rows(rows);
        self
    }

    async fn run(&self, sql: &str) -> R {
        self.admin.system_query(sql).execute().await?;
        Ok(())
    }

    async fn legacy(&self, table: &str, rows: u32) -> R {
        self.run(&format!(
            "CREATE TABLE {}.{table} {LEGACY_TABLE}",
            self.database
        ))
        .await?;
        self.run(&format!(
            "INSERT INTO {}.{table} SELECT generateUUIDv4(), 'events', toString(number), now64(3) FROM numbers({rows})",
            self.database
        ))
        .await
    }

    async fn sorting_key(&self, table: &str) -> Result<String, Box<dyn std::error::Error>> {
        Ok(self
            .admin
            .system_query("SELECT sorting_key FROM system.tables WHERE database = ? AND name = ?")
            .bind(&self.database)
            .bind(table)
            .fetch_one::<String>()
            .await?)
    }

    async fn comment(&self, table: &str) -> Result<String, Box<dyn std::error::Error>> {
        Ok(self
            .admin
            .system_query("SELECT comment FROM system.tables WHERE database = ? AND name = ?")
            .bind(&self.database)
            .bind(table)
            .fetch_one::<String>()
            .await?)
    }

    async fn tables_named(&self) -> Result<Vec<String>, Box<dyn std::error::Error>> {
        Ok(self
            .admin
            .system_query("SELECT name FROM system.tables WHERE database = ? ORDER BY name")
            .bind(&self.database)
            .fetch_all::<String>()
            .await?)
    }

    /// `(tenant, rows, distinct ids)` per tenant.
    async fn tenants(
        &self,
        table: &str,
    ) -> Result<Vec<(String, u64, u64)>, Box<dyn std::error::Error>> {
        Ok(self
            .admin
            .system_query(&format!(
                "SELECT toString(insight_tenant_id), count(), uniqExact(id) FROM {}.{table} \
                 GROUP BY insight_tenant_id ORDER BY insight_tenant_id",
                self.database
            ))
            .fetch_all::<(String, u64, u64)>()
            .await?)
    }

    async fn drop(self) -> R {
        self.run(&format!("DROP DATABASE {}", self.database))
            .await?;
        self.run(&format!("DROP USER {}", self.writer)).await?;
        self.run(&format!(
            "DROP ROLE heal_rw_{}",
            &self.database["heal_".len()..]
        ))
        .await
    }
}

fn role_statements(database: &str, role: &str) -> Vec<String> {
    let code: String = WRITER_ROLE
        .lines()
        .filter(|line| !line.trim_start().starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n");
    code.split(';')
        .map(str::trim)
        .filter(|statement| !statement.is_empty())
        .map(|statement| {
            statement
                .replace("insight_datasets", database)
                .replace("insight_v3_rw", role)
        })
        .collect()
}

#[tokio::test]
async fn a_table_without_the_tenant_column_is_rebuilt_with_every_row_on_the_install_tenant() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    stand.legacy("ds_events_1", 25).await?;

    let healed = stand.tables.heal(Some(tenant(TENANT_A))).await?;

    assert_eq!(healed.rebuilt, vec!["ds_events_1".to_owned()]);
    assert_eq!(stand.sorting_key("ds_events_1").await?, INGEST_SORTING_KEY);
    assert_eq!(
        stand.tenants("ds_events_1").await?,
        vec![(TENANT_A.to_string(), 25, 25)]
    );
    assert_eq!(stand.tables_named().await?, vec!["ds_events_1".to_owned()]);

    stand.drop().await
}

#[tokio::test]
async fn a_second_heal_changes_nothing() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    stand.legacy("ds_events_1", 5).await?;
    stand.tables.heal(Some(tenant(TENANT_A))).await?;

    let again = stand.tables.heal(Some(tenant(TENANT_A))).await?;

    assert_eq!(again, Healed::default());
    assert_eq!(
        stand.tenants("ds_events_1").await?,
        vec![(TENANT_A.to_string(), 5, 5)]
    );

    stand.drop().await
}

#[tokio::test]
async fn healed_tables_need_no_install_tenant() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    stand.legacy("ds_events_1", 2).await?;
    stand.tables.heal(Some(tenant(TENANT_A))).await?;

    assert_eq!(stand.tables.heal(None).await?, Healed::default());

    stand.drop().await
}

#[tokio::test]
async fn a_table_to_rebuild_and_no_install_tenant_stops_the_heal_and_changes_nothing() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    stand.legacy("ds_events_1", 3).await?;

    let refused = stand.tables.heal(None).await;

    assert!(
        matches!(refused, Err(HealError::NoInstallTenant(1))),
        "{refused:?}"
    );
    assert_eq!(stand.sorting_key("ds_events_1").await?, LEGACY_SORTING_KEY);

    stand.drop().await
}

#[tokio::test]
async fn no_dataset_tables_need_no_install_tenant() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };

    assert_eq!(stand.tables.heal(None).await?, Healed::default());

    stand.drop().await
}

#[tokio::test]
async fn a_scratch_table_left_by_a_stopped_heal_is_dropped_and_never_healed_itself() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    stand.legacy("ds_events_1", 4).await?;
    stand.legacy("ds_events_1__heal", 4).await?;

    let healed = stand.tables.heal(Some(tenant(TENANT_A))).await?;

    assert_eq!(healed.rebuilt, vec!["ds_events_1".to_owned()]);
    assert_eq!(stand.tables_named().await?, vec!["ds_events_1".to_owned()]);
    assert_eq!(
        stand.tenants("ds_events_1").await?,
        vec![(TENANT_A.to_string(), 4, 4)]
    );

    stand.drop().await
}

#[tokio::test]
async fn a_foreign_table_with_the_scratch_name_is_refused_and_kept_with_its_rows() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    stand
        .run(&format!(
            "CREATE TABLE {}.ds_report__heal (seq UInt64) ENGINE = MergeTree ORDER BY seq",
            stand.database
        ))
        .await?;
    stand
        .run(&format!(
            "INSERT INTO {}.ds_report__heal VALUES (7)",
            stand.database
        ))
        .await?;

    let refused = stand.tables.heal(Some(tenant(TENANT_A))).await;

    assert!(
        matches!(
            refused,
            Err(HealError::Table(DatasetTableError::NotOurs(ref name))) if name == "ds_report__heal"
        ),
        "{refused:?}"
    );
    assert_eq!(
        stand.tables_named().await?,
        vec!["ds_report__heal".to_owned()]
    );
    let rows = stand
        .admin
        .system_query(&format!(
            "SELECT seq FROM {}.ds_report__heal",
            stand.database
        ))
        .fetch_all::<u64>()
        .await?;
    assert_eq!(rows, vec![7]);

    stand.drop().await
}

#[tokio::test]
async fn a_restamp_stopped_before_the_exchange_continues_from_its_copy() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    stand.tables.provision("ds_events_1").await?;
    stand
        .tables
        .insert("ds_events_1", tenant(TENANT_B), "events", "{}")
        .await?;
    stand
        .run(&format!(
            "INSERT INTO {}.ds_events_1 (id, table_name, raw_data, received_at) \
             SELECT generateUUIDv4(), 'events', '{{}}', now64(3) FROM numbers(2)",
            stand.database
        ))
        .await?;
    let mark = stage::mark(1);
    stand
        .run(&format!(
            "CREATE TABLE {db}.ds_events_1__heal AS {db}.ds_events_1 COMMENT '{mark}'",
            db = stand.database
        ))
        .await?;

    let healed = stand.tables.heal(Some(tenant(TENANT_A))).await?;

    assert_eq!(healed.restamped, vec!["ds_events_1".to_owned()]);
    assert_eq!(stand.tables_named().await?, vec!["ds_events_1".to_owned()]);
    assert_eq!(
        stand.comment("ds_events_1").await?,
        mark,
        "the table is the scratch table the stopped heal made"
    );
    assert_eq!(
        stand.tenants("ds_events_1").await?,
        vec![(TENANT_A.to_string(), 2, 2), (TENANT_B.to_string(), 1, 1)]
    );

    stand.drop().await
}

#[tokio::test]
async fn rows_written_without_a_tenant_move_to_the_install_tenant() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    stand.tables.provision("ds_events_1").await?;
    stand
        .tables
        .insert("ds_events_1", tenant(TENANT_A), "events", "{}")
        .await?;
    stand
        .run(&format!(
            "INSERT INTO {}.ds_events_1 (id, table_name, raw_data, received_at) \
             SELECT generateUUIDv4(), 'events', '{{}}', now64(3) FROM numbers(3)",
            stand.database
        ))
        .await?;

    let healed = stand.tables.heal(Some(tenant(TENANT_A))).await?;

    assert_eq!(healed.restamped, vec!["ds_events_1".to_owned()]);
    assert_eq!(
        stand.tenants("ds_events_1").await?,
        vec![(TENANT_A.to_string(), 4, 4)]
    );

    stand.drop().await
}

#[tokio::test]
async fn a_restamp_keeps_the_tenant_of_every_row_that_has_one() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    stand.tables.provision("ds_events_1").await?;
    stand
        .tables
        .insert("ds_events_1", tenant(TENANT_B), "events", "{}")
        .await?;
    stand
        .run(&format!(
            "INSERT INTO {}.ds_events_1 (id, table_name, raw_data, received_at) \
             SELECT generateUUIDv4(number), 'events', '{{}}', now64(3) FROM numbers(2)",
            stand.database
        ))
        .await?;

    stand.tables.heal(Some(tenant(TENANT_A))).await?;

    assert_eq!(
        stand.tenants("ds_events_1").await?,
        vec![(TENANT_A.to_string(), 2, 2), (TENANT_B.to_string(), 1, 1)]
    );

    stand.drop().await
}

#[tokio::test]
async fn a_heal_stopped_after_the_exchange_is_finished_by_the_next_without_a_lost_row() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    stand.tables.provision("ds_events_1").await?;
    for _ in 0..2 {
        stand
            .tables
            .insert("ds_events_1", tenant(TENANT_A), "events", "{}")
            .await?;
    }
    stand.legacy("ds_events_1__heal", 1).await?;
    stand
        .run(&format!(
            "INSERT INTO {db}.ds_events_1__heal SELECT id, table_name, raw_data, received_at \
             FROM {db}.ds_events_1",
            db = stand.database
        ))
        .await?;

    let healed = stand.tables.heal(Some(tenant(TENANT_A))).await?;

    assert_eq!(healed, Healed::default());
    assert_eq!(stand.tables_named().await?, vec!["ds_events_1".to_owned()]);
    assert_eq!(
        stand.tenants("ds_events_1").await?,
        vec![(TENANT_A.to_string(), 3, 3)]
    );

    stand.drop().await
}

#[tokio::test]
async fn a_top_up_over_many_ranges_copies_every_missing_row() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    let stand = stand.with_heal_range_rows(1);
    stand.tables.provision("ds_events_1").await?;
    stand
        .run(&format!(
            "CREATE TABLE {}.ds_events_1__heal {LEGACY_TABLE}",
            stand.database
        ))
        .await?;
    stand
        .run(&format!(
            "INSERT INTO {}.ds_events_1__heal SELECT generateUUIDv4(), 'events', '{{}}', \
             now64(3) - toIntervalHour(number * 2) FROM numbers(3)",
            stand.database
        ))
        .await?;

    let healed = stand.tables.heal(Some(tenant(TENANT_A))).await?;

    assert_eq!(healed, Healed::default());
    assert_eq!(stand.tables_named().await?, vec!["ds_events_1".to_owned()]);
    assert_eq!(
        stand.tenants("ds_events_1").await?,
        vec![(TENANT_A.to_string(), 3, 3)]
    );

    stand.drop().await
}

#[tokio::test]
async fn each_tenant_pages_and_counts_only_its_own_records() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    stand.tables.provision("ds_events_1").await?;
    for (owner, records) in [(TENANT_A, 2), (TENANT_B, 3)] {
        for n in 0..records {
            stand
                .tables
                .insert(
                    "ds_events_1",
                    tenant(owner),
                    "events",
                    &format!("{{\"n\":{n}}}"),
                )
                .await?;
        }
    }
    let page = Page {
        limit: 10,
        offset: 0,
        order: "received_at DESC",
    };

    for (owner, records) in [(TENANT_A, 2_u64), (TENANT_B, 3)] {
        let read = stand
            .tables
            .page("ds_events_1", tenant(owner), page)
            .await?;
        assert_eq!(read.len() as u64, records, "the page of {owner}");
        assert_eq!(
            stand.tables.count("ds_events_1", tenant(owner)).await?,
            records,
            "the count of {owner}"
        );
    }

    stand.drop().await
}

#[tokio::test]
async fn a_scoped_read_of_a_dataset_table_sees_only_the_callers_rows() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    stand.legacy("ds_events_1", 2).await?;
    stand.tables.heal(Some(tenant(TENANT_A))).await?;
    stand
        .tables
        .insert("ds_events_1", tenant(TENANT_B), "events", "{}")
        .await?;
    let sql = format!("SELECT count() FROM {}.ds_events_1", stand.database);

    for (owner, records) in [(TENANT_A, 2_u64), (TENANT_B, 1)] {
        let ctx = SecurityContext::builder()
            .subject_id(Uuid::from_u128(1))
            .subject_tenant_id(owner)
            .build()?;
        let seen = stand
            .admin
            .scoped(&ctx)?
            .query(&sql)?
            .fetch_one::<u64>()
            .await?;
        assert_eq!(seen, records, "the scoped read of {owner}");
    }

    stand.drop().await
}
