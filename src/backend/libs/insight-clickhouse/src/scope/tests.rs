use std::collections::BTreeSet;

use toolkit_security::SecurityContext;
use uuid::Uuid;

use super::reads::{Relation, relations_read};
use super::{DEFAULT_TENANT_COLUMN, TENANT_COLUMNS, TenantScope, table_filters, tenant_column};
use crate::{Client, Config, Error, test_support};

pub(super) type R = Result<(), Box<dyn std::error::Error>>;

pub(super) const TENANT: Uuid = Uuid::from_u128(0x0004_377a);
pub(super) const OTHER_TENANT: Uuid = Uuid::from_u128(0x0004_377b);

pub(super) fn ctx(tenant: Uuid) -> Result<SecurityContext, Box<dyn std::error::Error>> {
    Ok(SecurityContext::builder()
        .subject_id(Uuid::from_u128(1))
        .subject_tenant_id(tenant)
        .build()?)
}

fn keys(sql: &str) -> Result<Vec<String>, String> {
    Ok(relations_read(sql)?
        .iter()
        .map(|relation| match &relation.database {
            Some(database) => format!("{database}.{}", relation.table),
            None => relation.table.clone(),
        })
        .collect())
}

#[test]
fn every_relation_a_statement_reads_is_listed_wherever_it_appears() -> R {
    let cases: &[(&str, &[&str])] = &[
        ("SELECT 1", &[]),
        ("SELECT x FROM gold.a", &["gold.a"]),
        ("SELECT x FROM a", &["a"]),
        (
            "SELECT x FROM gold.a AS a JOIN silver.b AS b ON a.id = b.id \
             LEFT JOIN identity.c c ON c.id = a.id",
            &["gold.a", "identity.c", "silver.b"],
        ),
        (
            "SELECT x FROM (SELECT x FROM (SELECT x FROM silver.deep) AS d) AS e",
            &["silver.deep"],
        ),
        (
            "WITH rows AS (SELECT x FROM silver.inner_rows) SELECT x FROM rows",
            &["rows", "silver.inner_rows"],
        ),
        (
            "SELECT x FROM gold.a WHERE (t, x) IN (SELECT t, x FROM identity.person_map \
             WHERE person_id = ?)",
            &["gold.a", "identity.person_map"],
        ),
        (
            "SELECT x FROM gold.a WHERE x NOT IN (SELECT x FROM identity.account_assignment)",
            &["gold.a", "identity.account_assignment"],
        ),
        (
            "SELECT x, (SELECT max(y) FROM silver.scalar) AS y FROM gold.a",
            &["gold.a", "silver.scalar"],
        ),
        (
            "SELECT x FROM gold.a WHERE EXISTS (SELECT 1 FROM silver.exists_in)",
            &["gold.a", "silver.exists_in"],
        ),
        (
            "SELECT x FROM gold.a UNION ALL SELECT x FROM gold.b",
            &["gold.a", "gold.b"],
        ),
        ("SELECT x FROM silver.a AS a FINAL WHERE 1", &["silver.a"]),
        (
            "SELECT dimensions.1, t.dimensions.2[1] FROM gold.a AS t \
             WHERE indexOf(dimensions.1, 'k') = 0",
            &["gold.a"],
        ),
        ("SELECT number FROM numbers(3)", &[]),
        (
            "SELECT id FROM silver.r AS t FINAL \
             WHERE s != '\\\\' OR id IN (SELECT id FROM silver.b) -- '",
            &["silver.b", "silver.r"],
        ),
        (
            "SELECT id FROM silver.r AS t \
             WHERE dims.1 != '\\\\' OR id IN (SELECT id FROM silver.b) -- '",
            &["silver.b", "silver.r"],
        ),
        (
            "WITH multiIf(e.k = ?, ?, 'v') AS role, toString(e.d) AS sort_source \
             SELECT role, sort_source FROM gold.e AS e ORDER BY role",
            &["gold.e"],
        ),
        (
            "WITH (SELECT max(x) FROM silver.cap) AS cap, rows AS (SELECT x FROM silver.r) \
             SELECT x FROM rows WHERE x < cap",
            &["rows", "silver.cap", "silver.r"],
        ),
        (
            "SELECT x FROM (WITH (SELECT 1 FROM silver.inner_cap) AS c SELECT c AS x)",
            &["silver.inner_cap"],
        ),
        (
            "SELECT x FROM gold.a SETTINGS join_use_nulls = 1",
            &["gold.a"],
        ),
    ];

    for (sql, expected) in cases {
        let found = keys(sql)?;
        assert_eq!(found, *expected, "should list the relations read by: {sql}");
    }
    Ok(())
}

#[test]
fn a_read_the_filter_cannot_bind_is_refused() {
    let refused = [
        "SELECT x FROM gold.a SETTINGS additional_table_filters = {}",
        "SELECT x FROM (SELECT x FROM gold.a SETTINGS additional_table_filters = {})",
        "SELECT x FROM gold.a SETTINGS max_threads = 1, additional_result_filter = 'x'",
        "SELECT x FROM gold.a SETTINGS readonly = 0",
        "SELECT x FROM gold.a FORMAT JSON",
        "SELECT x FROM remote('h', gold.a)",
        "SELECT x FROM clusterAllReplicas('c', gold.a)",
        "SELECT x FROM url('http://h/x', CSV)",
        "SELECT x FROM merge('gold', '.*')",
        "SELECT dictGet('d', 'v', x) FROM gold.a",
        "SELECT joinGet('j', 'v', x) FROM gold.a",
        "SELECT x FROM gold.a WHERE x IN identity.person_map",
        "SELECT x FROM gold.a WHERE in(x, identity.person_map)",
        "SELECT x FROM gold.a WHERE x IN ((identity.person_map))",
        "SELECT x FROM gold.a WHERE x NOT IN (((identity.person_map)))",
        "SELECT `in`(x, identity.person_map) FROM gold.a",
        "SELECT \"globalIn\"(x, identity.person_map) FROM gold.a",
        "SELECT `dictGet`('d', 'v', x) FROM gold.a",
        "SELECT `joinGet`('j', 'v', x) FROM gold.a",
        "SELECT x FROM `gold`.`a-b`",
        "SELECT x FROM a.b.c",
        "INSERT INTO gold.a VALUES (1)",
        "DROP TABLE gold.a",
        "SELECT 1; SELECT 2",
        "",
    ];

    for sql in refused {
        assert!(relations_read(sql).is_err(), "should refuse: {sql}");
    }
}

#[test]
fn a_context_without_a_tenant_reads_nothing() {
    let client = Client::new(Config::new("http://localhost:8123", "insight"));

    let refused = client.scoped(&SecurityContext::anonymous());

    assert!(matches!(refused, Err(Error::InvalidQuery(_))));
}

#[test]
fn each_relation_is_keyed_by_its_database_and_bound_by_its_tenant_column() -> R {
    let relations: BTreeSet<Relation> = relations_read(
        "SELECT x FROM own AS o JOIN product_usage.usage_events u ON 1 \
         JOIN identity.person_map p ON 1 JOIN system.tables t ON 1",
    )?;
    let scope = TenantScope::of(&ctx(TENANT)?)?;

    let filters = table_filters(&relations, "insight", scope).ok_or("no filters")?;

    let tenant = TENANT.to_string();
    assert_eq!(
        filters,
        format!(
            "{{'insight.own': 'insight_tenant_id = \\'{tenant}\\'', \
             'identity.person_map': 'insight_tenant_id = \\'{tenant}\\'', \
             'product_usage.usage_events': 'tenant_id = \\'{tenant}\\'', \
             'system.tables': 'insight_tenant_id = \\'{tenant}\\''}}"
        )
    );
    Ok(())
}

#[test]
fn a_relation_whose_tenant_column_differs_is_named_in_the_table() {
    let cases = [
        ("product_usage.usage_events", "tenant_id"),
        ("gold.git_metric_evidence", "insight_tenant_id"),
        ("insight.ai_metric_observations", "insight_tenant_id"),
        ("identity.identity_persons", "insight_tenant_id"),
        ("identity.account_assignment", "insight_tenant_id"),
        ("silver.class_person_absences", "insight_tenant_id"),
    ];

    for (relation, column) in cases {
        assert_eq!(tenant_column(relation), column, "{relation}");
    }
}

const TENANT_STORES: &str = include_str!("../../../../../ingestion/config/tenant-stores.yaml");

#[derive(Debug, serde::Deserialize)]
struct TenantStores {
    clickhouse: TenantStore,
}

#[derive(Debug, serde::Deserialize)]
struct TenantStore {
    standard: StandardTenantColumn,
    exceptions: Vec<TenantStoreException>,
}

#[derive(Debug, serde::Deserialize)]
struct StandardTenantColumn {
    column: String,
}

#[derive(Debug, serde::Deserialize)]
struct TenantStoreException {
    database: String,
    table: String,
    column: Option<String>,
}

#[test]
fn the_reader_binds_each_catalogued_relation_by_the_catalogued_tenant_column() -> R {
    let stores: TenantStores = serde_yaml::from_str(TENANT_STORES)?;
    assert_eq!(stores.clickhouse.standard.column, DEFAULT_TENANT_COLUMN);

    let mut checked = BTreeSet::new();
    for exception in &stores.clickhouse.exceptions {
        let Some(column) = &exception.column else {
            continue;
        };
        let relation =
            format!("{}.{}", exception.database, exception.table).replace(['*', '?'], "x");
        assert_eq!(tenant_column(&relation), column, "{relation}");
        checked.insert(relation);
    }

    for (relation, _) in TENANT_COLUMNS {
        assert!(
            checked.contains(*relation),
            "{relation} is not in the tenant store catalogue"
        );
    }
    Ok(())
}

#[test]
fn a_read_of_no_relation_carries_no_filter() -> R {
    let relations = relations_read("SELECT 1 FROM numbers(1)")?;
    let scope = TenantScope::of(&ctx(TENANT)?)?;

    assert_eq!(table_filters(&relations, "insight", scope), None);
    Ok(())
}

#[derive(Debug, serde::Serialize, serde::Deserialize, clickhouse::Row)]
pub(super) struct IdRow {
    pub(super) id: u64,
}

#[tokio::test]
async fn a_scoped_read_sends_the_filters_and_the_tenant_as_quota_key() -> R {
    let capture = test_support::Capture::start().await?;
    let client = Client::new(Config::new(capture.url(), "insight"));

    client
        .scoped(&ctx(TENANT)?)?
        .query("SELECT id FROM gold.a WHERE id = ?")?
        .bind(1)
        .fetch_all::<IdRow>()
        .await?;
    client
        .system_query("SELECT id FROM gold.a")
        .fetch_all::<IdRow>()
        .await?;

    for setting in ["additional_table_filters", "quota_key", "enable_analyzer"] {
        let refused = client
            .scoped(&ctx(TENANT)?)?
            .query("SELECT id FROM gold.a")?
            .with_setting(setting, "0");
        assert!(
            matches!(refused, Err(Error::InvalidQuery(_))),
            "should refuse: {setting}"
        );
    }

    let received = capture.received();
    let [scoped, system] = received.as_slice() else {
        panic!("two requests are sent: {received:?}");
    };
    let tenant = TENANT.to_string();
    assert_eq!(scoped.pair("quota_key"), Some(tenant.as_str()));
    assert_eq!(
        scoped.pair("additional_table_filters"),
        Some(format!("{{'gold.a': 'insight_tenant_id = \\'{tenant}\\''}}").as_str())
    );
    assert_eq!(system.pair("additional_table_filters"), None);
    assert_eq!(system.pair("quota_key"), None);
    Ok(())
}

const URL_VAR: &str = "INTEGRATION_TESTS_CLICKHOUSE_URL";

pub(super) fn live_client() -> Option<Client> {
    let url = std::env::var(URL_VAR).unwrap_or_default();
    if url.is_empty() {
        eprintln!("skipping: {URL_VAR} not set");
        return None;
    }
    let mut config = Config::new(url, "default");
    if let (Ok(user), Ok(password)) = (
        std::env::var("INTEGRATION_TESTS_CLICKHOUSE_USER"),
        std::env::var("INTEGRATION_TESTS_CLICKHOUSE_PASSWORD"),
    ) && !user.is_empty()
    {
        config = config.with_auth(user, password);
    }
    Some(Client::new(config))
}

pub(super) async fn run(client: &Client, sql: &str) -> Result<(), Error> {
    client.system_query(sql).execute().await?;
    Ok(())
}

/// Two tenants' rows in a UUID-keyed table, a String-keyed table and a view
/// over the first; each statement shape must return the caller's rows only.
#[tokio::test]
async fn a_scoped_read_sees_only_its_tenant_in_every_statement_shape() -> R {
    let Some(client) = live_client() else {
        return Ok(());
    };
    let suffix = Uuid::new_v4().simple().to_string();
    let facts = format!("default.scope_facts_{suffix}");
    let people = format!("default.scope_people_{suffix}");
    let view = format!("default.scope_view_{suffix}");

    run(
        &client,
        &format!(
            "CREATE TABLE {facts} (insight_tenant_id UUID, id UInt64) \
             ENGINE = ReplacingMergeTree ORDER BY (insight_tenant_id, id)"
        ),
    )
    .await?;
    run(
        &client,
        &format!(
            "CREATE TABLE {people} (insight_tenant_id String, id UInt64) \
             ENGINE = MergeTree ORDER BY id"
        ),
    )
    .await?;
    run(
        &client,
        &format!("CREATE VIEW {view} AS SELECT * FROM {facts}"),
    )
    .await?;
    run(
        &client,
        &format!("INSERT INTO {facts} VALUES ('{TENANT}', 1), ('{OTHER_TENANT}', 2)"),
    )
    .await?;
    run(
        &client,
        &format!("INSERT INTO {people} VALUES ('{TENANT}', 1), ('{OTHER_TENANT}', 2)"),
    )
    .await?;

    let shapes = [
        format!("SELECT id FROM {facts}"),
        format!("SELECT id FROM {people}"),
        format!("SELECT id FROM {view}"),
        format!("SELECT f.id AS id FROM {facts} AS f LEFT JOIN {people} AS p ON p.id = f.id"),
        format!("SELECT p.id AS id FROM {facts} AS f CROSS JOIN {people} AS p"),
        format!("SELECT id FROM (SELECT id FROM {people})"),
        format!("WITH rows AS (SELECT id FROM {facts}) SELECT id FROM rows"),
        format!(
            "WITH (SELECT max(id) FROM {people}) AS cap \
             SELECT id FROM {facts} AS f FINAL WHERE id <= cap"
        ),
        format!("SELECT id FROM {people} WHERE id IN (SELECT id FROM {facts})"),
        format!("SELECT assumeNotNull((SELECT max(id) FROM {facts})) AS id"),
        format!("SELECT id FROM {facts} UNION ALL SELECT id FROM {people}"),
    ];

    let mut outcome = Ok(());
    for sql in &shapes {
        let rows = client
            .scoped(&ctx(TENANT)?)?
            .query(sql)?
            .fetch_all::<IdRow>()
            .await?;
        let ids: BTreeSet<u64> = rows.iter().map(|row| row.id).collect();
        if ids != BTreeSet::from([1]) {
            outcome = Err(format!("should read tenant rows only: {sql} -> {ids:?}"));
            break;
        }
    }

    for relation in [&view, &people, &facts] {
        run(&client, &format!("DROP TABLE IF EXISTS {relation}")).await?;
    }
    outcome.map_err(Into::into)
}
