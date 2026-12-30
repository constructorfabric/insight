use chrono::Utc;
use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::v3::domain::access::TenantId;
use crate::v3::domain::datasets::Finish;
use crate::v3::store::dataset_tables::Page;
use crate::v3::store::datasets::memory::MemoryDatasets;

type R = Result<(), Box<dyn std::error::Error>>;

const URL_VAR: &str = "INTEGRATION_TESTS_CLICKHOUSE_URL";
const CLUSTER_VAR: &str = "INTEGRATION_TESTS_CLICKHOUSE_CLUSTER";
const TABLE: &str = "ds_synthetic_events_1";
const TENANT_A: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00a1);
const TENANT_B: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00b2);

/// A database of its own with one dataset table, and the dataset `events`
/// ready in tenants A and B over it. With `INTEGRATION_TESTS_CLICKHOUSE_CLUSTER`
/// set, the database is Replicated on that cluster.
struct Stand {
    admin: insight_clickhouse::Client,
    database: String,
    cluster: Option<String>,
    tables: DatasetTables,
    datasets: MemoryDatasets,
}

impl Stand {
    async fn new() -> Result<Option<Self>, Box<dyn std::error::Error>> {
        let url = std::env::var(URL_VAR).unwrap_or_default();
        if url.is_empty() {
            eprintln!("skipping: {URL_VAR} not set");
            return Ok(None);
        }
        let cluster = std::env::var(CLUSTER_VAR)
            .ok()
            .filter(|name| !name.is_empty());
        let database = format!("batch_{}", Uuid::now_v7().simple());
        let admin = insight_clickhouse::Client::new(config_of(&url, "default", None));
        let create = match &cluster {
            Some(name) => format!(
                "CREATE DATABASE {database} ON CLUSTER {name} \
                 ENGINE = Replicated('/clickhouse/databases/{database}', '{{shard}}', '{{replica}}')"
            ),
            None => format!("CREATE DATABASE {database}"),
        };
        admin.system_query(&create).execute().await?;
        let tables = DatasetTables::new(insight_clickhouse::Client::new(config_of(
            &url,
            &database,
            cluster.as_deref(),
        )));
        tables.provision(TABLE).await?;
        if let Some(name) = &cluster {
            writable_on_every_replica(&admin, name, &database).await?;
        }

        let datasets = MemoryDatasets::at(Utc::now());
        for tenant in [TENANT_A, TENANT_B] {
            ready(&datasets.scoped(id_of(tenant)?)).await?;
        }

        Ok(Some(Self {
            admin,
            database,
            cluster,
            tables,
            datasets,
        }))
    }

    async fn send(
        &self,
        tenant: Uuid,
        keys: &[&str],
    ) -> Result<Landed, Box<dyn std::error::Error>> {
        self.send_many(tenant, keys.iter().map(|key| (*key).to_owned()).collect())
            .await
    }

    async fn send_many(
        &self,
        tenant: Uuid,
        keys: Vec<String>,
    ) -> Result<Landed, Box<dyn std::error::Error>> {
        self.settled().await?;
        self.send_now(tenant, keys).await
    }

    async fn send_now(
        &self,
        tenant: Uuid,
        keys: Vec<String>,
    ) -> Result<Landed, Box<dyn std::error::Error>> {
        let datasets = self.datasets.scoped(id_of(tenant)?);
        let submitted = keys
            .into_iter()
            .map(|key| Submitted {
                raw_data: json!({ "key": key, "tenant": tenant }),
                key,
            })
            .collect();
        let batch = Batch::parse(submitted, 5_000)?;

        Ok(DatasetIngest::new(&datasets, &self.tables)
            .receive_batch(Tenant::from(id_of(tenant)?), &events(), batch)
            .await?)
    }

    async fn settled(&self) -> R {
        if let Some(name) = &self.cluster {
            self.admin
                .system_query(&format!(
                    "SYSTEM SYNC REPLICA ON CLUSTER {name} {}.{TABLE}",
                    self.database
                ))
                .execute()
                .await?;
        }
        Ok(())
    }

    async fn keys_of(&self, tenant: Uuid) -> Result<Vec<String>, Box<dyn std::error::Error>> {
        self.settled().await?;
        let page = Page {
            limit: 100,
            offset: 0,
            order: "received_at ASC",
        };
        let records = self
            .tables
            .page(TABLE, Tenant::from(id_of(tenant)?), page)
            .await?;
        let mut keys: Vec<String> = records
            .into_iter()
            .map(|record| {
                assert_eq!(record.raw_data["tenant"], json!(tenant), "{record:?}");
                record.raw_data["key"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect();
        keys.sort();
        Ok(keys)
    }

    async fn drop(self) -> R {
        self.admin
            .system_query(&match &self.cluster {
                Some(name) => format!(
                    "DROP DATABASE IF EXISTS {} ON CLUSTER {name} SYNC",
                    self.database
                ),
                None => format!("DROP DATABASE IF EXISTS {}", self.database),
            })
            .execute()
            .await?;
        Ok(())
    }
}

/// A replicated table is read-only on a replica until that replica has set
/// it up in Keeper, which can lag the CREATE.
async fn writable_on_every_replica(
    admin: &insight_clickhouse::Client,
    cluster: &str,
    database: &str,
) -> R {
    let started = std::time::Instant::now();
    let probe = format!(
        "SELECT toUInt64(count()) AS replicas, toUInt64(countIf(NOT is_readonly)) AS writable \
         FROM clusterAllReplicas('{cluster}', system.replicas) WHERE database = '{database}' AND table = '{TABLE}'"
    );
    while started.elapsed() < std::time::Duration::from_secs(30) {
        let (replicas, writable): (u64, u64) = admin.system_query(&probe).fetch_one().await?;
        if replicas >= 2 && writable == replicas {
            eprintln!(
                "{TABLE} writable on {replicas} replicas after {:?}",
                started.elapsed()
            );
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    Err(format!("{database}.{TABLE} stayed read-only on a replica for 30 s").into())
}

fn config_of(url: &str, database: &str, cluster: Option<&str>) -> insight_clickhouse::Config {
    let mut config = insight_clickhouse::Config::new(url, database);
    if let Some(name) = cluster {
        config = config.with_topology(insight_clickhouse::Topology::new(true, name));
    }
    match (
        std::env::var("INTEGRATION_TESTS_CLICKHOUSE_USER"),
        std::env::var("INTEGRATION_TESTS_CLICKHOUSE_PASSWORD"),
    ) {
        (Ok(user), Ok(password)) if !user.is_empty() => config.with_auth(user, password),
        _ => config,
    }
}

fn id_of(tenant: Uuid) -> Result<TenantId, String> {
    TenantId::new(tenant).ok_or_else(|| format!("{tenant} is nil"))
}

fn events() -> DefinitionId {
    DefinitionId::parse("events").unwrap_or_else(|error| panic!("the name parses: {error}"))
}

async fn ready(datasets: &MemoryDatasets) -> R {
    let attempt = datasets
        .take_create(&events(), &json!({ "title": "Events", "fields": [] }))
        .await?
        .attempt();
    for written in [Finish::Provisioned(TABLE.to_owned()), Finish::Ready] {
        datasets.finish(&events(), &attempt.token, written).await?;
    }
    Ok(())
}

fn landed(received: usize, stored: usize) -> Landed {
    Landed { received, stored }
}

#[tokio::test]
async fn a_retried_batch_adds_no_records() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };

    let first = stand.send(TENANT_A, &["a", "b", "c"]).await?;
    let retried = stand.send(TENANT_A, &["a", "b", "c"]).await?;
    let overlapping = stand.send(TENANT_A, &["c", "d"]).await?;

    assert_eq!(first, landed(3, 3));
    assert_eq!(retried, landed(3, 0));
    assert_eq!(overlapping, landed(2, 1));
    assert_eq!(stand.keys_of(TENANT_A).await?, ["a", "b", "c", "d"]);
    stand.drop().await
}

#[tokio::test]
async fn records_stay_in_the_tenant_that_sent_them_under_the_same_keys() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };

    let of_a = stand.send(TENANT_A, &["a", "b"]).await?;
    let of_b = stand.send(TENANT_B, &["a", "b", "c"]).await?;
    let a_again = stand.send(TENANT_A, &["a", "c"]).await?;

    assert_eq!(of_a, landed(2, 2));
    assert_eq!(
        of_b,
        landed(3, 3),
        "the records of A are no duplicates for B"
    );
    assert_eq!(
        a_again,
        landed(2, 1),
        "the record `c` of B is no duplicate for A"
    );
    assert_eq!(stand.keys_of(TENANT_A).await?, ["a", "b", "c"]);
    assert_eq!(stand.keys_of(TENANT_B).await?, ["a", "b", "c"]);
    stand.drop().await
}

#[tokio::test]
async fn a_retry_of_a_batch_read_in_several_parts_adds_no_records() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    let keys: Vec<String> = (0..2_500).map(|index| format!("event-{index}")).collect();

    let first = stand.send_many(TENANT_A, keys.clone()).await?;
    let retried = stand.send_many(TENANT_A, keys).await?;

    assert_eq!(first, landed(2_500, 2_500));
    assert_eq!(retried, landed(2_500, 0));
    stand.drop().await
}

fn keyed_records(keys: usize) -> Vec<crate::v3::store::dataset_tables::Keyed> {
    let batch = Batch::parse(
        (0..keys)
            .map(|index| Submitted {
                key: format!("event-{index}"),
                raw_data: json!({ "key": format!("event-{index}"), "tenant": TENANT_A }),
            })
            .collect(),
        5_000,
    )
    .unwrap_or_else(|error| panic!("the batch parses: {error}"));

    super::keyed(&events(), batch).unwrap_or_else(|error| panic!("the batch is keyed: {error}"))
}

#[tokio::test]
async fn two_concurrent_inserts_of_one_batch_land_once() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    let tenant = Tenant::from(id_of(TENANT_A)?);
    let requested: Vec<Uuid> = keyed_records(300).iter().map(|record| record.id).collect();

    let (one, two) = tokio::join!(
        stand
            .tables
            .insert_batch(TABLE, tenant, "events", &requested, keyed_records(300)),
        stand
            .tables
            .insert_batch(TABLE, tenant, "events", &requested, keyed_records(300)),
    );
    one?;
    two?;

    stand.settled().await?;
    assert_eq!(stand.tables.count(TABLE, tenant).await?, 300);
    stand.drop().await
}

#[tokio::test]
async fn a_standalone_table_keeps_the_insert_tokens_and_the_migration_gives_old_tables_the_window()
-> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    if stand.cluster.is_some() {
        assert_eq!(
            stand.tables.keep_insert_tokens().await?,
            Vec::<String>::new()
        );
        return stand.drop().await;
    }
    stand
        .admin
        .system_query(&format!(
            "CREATE TABLE {}.ds_old_1 (insight_tenant_id UUID, id UUID, table_name String, raw_data String, \
             received_at DateTime64(3, 'UTC')) ENGINE = MergeTree ORDER BY (insight_tenant_id, table_name, received_at, id)",
            stand.database
        ))
        .execute()
        .await?;

    let first = stand.tables.keep_insert_tokens().await?;
    let second = stand.tables.keep_insert_tokens().await?;

    assert_eq!(
        first,
        ["ds_old_1"],
        "the provisioned table has the window from its CREATE"
    );
    assert_eq!(second, Vec::<String>::new());
    stand.drop().await
}

#[tokio::test]
async fn an_exact_retry_lands_once_even_when_its_read_lags_the_first_insert() -> R {
    let Some(stand) = Stand::new().await? else {
        return Ok(());
    };
    let keys: Vec<String> = (0..50).map(|index| format!("event-{index}")).collect();

    stand.send_now(TENANT_A, keys.clone()).await?;
    stand.send_now(TENANT_A, keys).await?;

    stand.settled().await?;
    assert_eq!(
        stand
            .tables
            .count(TABLE, Tenant::from(id_of(TENANT_A)?))
            .await?,
        50
    );
    stand.drop().await
}
