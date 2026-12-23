use serde_json::{Value, json};
use uuid::Uuid;

use crate::v3::domain::access::{PersonId, TenantId};
use crate::v3::domain::query::metric_query::{
    MetricQuery, MetricRunError, MetricRunner, People, Warehouse,
};
use crate::v3::window_live_tests::{execute, live_client};

const TENANT_A: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00a1);
const TENANT_B: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00b2);
const PERSON_A: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0a01);
const PERSON_B: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0b01);

struct Stand {
    warehouse: Warehouse,
    client: insight_clickhouse::Client,
    database: String,
}

async fn stand_or_skip() -> Option<Stand> {
    let client = live_client()?;
    let database = format!("scope_{}", Uuid::now_v7().simple());
    execute(&client, &format!("CREATE DATABASE {database}")).await;
    execute(
        &client,
        &format!(
            "CREATE TABLE {database}.identity_persons (insight_tenant_id UUID, person_id UUID, \
             value_type String, value_effective String, created_at DateTime) \
             ENGINE = MergeTree ORDER BY (insight_tenant_id, person_id)"
        ),
    )
    .await;
    execute(
        &client,
        &format!(
            "CREATE TABLE {database}.commits (insight_tenant_id UUID, author String, lines Int32) \
             ENGINE = MergeTree ORDER BY (insight_tenant_id, author)"
        ),
    )
    .await;
    execute(
        &client,
        &format!(
            "CREATE TABLE {database}.untenanted (author String, lines Int32) \
             ENGINE = MergeTree ORDER BY author"
        ),
    )
    .await;

    let stand = Stand {
        warehouse: Warehouse::for_tests(
            insight_clickhouse::Client::new(client.config().clone()),
            People::new(database.clone()),
        ),
        client,
        database,
    };
    stand.seed().await;
    Some(stand)
}

impl Stand {
    async fn seed(&self) {
        let database = &self.database;
        execute(
            &self.client,
            &format!(
                "INSERT INTO {database}.identity_persons VALUES \
                 ('{TENANT_A}', '{PERSON_A}', 'email', 'ada@example.com', '2026-01-01 00:00:00'), \
                 ('{TENANT_A}', '{PERSON_A}', 'display_name', 'Ada of A', '2026-01-01 00:00:00'), \
                 ('{TENANT_B}', '{PERSON_B}', 'email', 'ada@example.com', '2026-01-01 00:00:00'), \
                 ('{TENANT_B}', '{PERSON_B}', 'display_name', 'Ada of B', '2026-01-01 00:00:00')"
            ),
        )
        .await;
        execute(
            &self.client,
            &format!(
                "INSERT INTO {database}.commits VALUES \
                 ('{TENANT_A}', 'ada@example.com', 10), ('{TENANT_A}', 'ada@example.com', 5), \
                 ('{TENANT_B}', 'ada@example.com', 100)"
            ),
        )
        .await;
        execute(
            &self.client,
            &format!("INSERT INTO {database}.untenanted VALUES ('ada@example.com', 1)"),
        )
        .await;
    }

    async fn drop_database(&self) {
        execute(
            &self.client,
            &format!("DROP DATABASE IF EXISTS {}", self.database),
        )
        .await;
    }

    fn runner(&self, tenant: Uuid) -> MetricRunner {
        let tenant = TenantId::new(tenant).unwrap_or_else(|| panic!("a seeded tenant is not nil"));
        self.warehouse.of(tenant)
    }

    fn metric(&self, table: &str) -> MetricQuery {
        serde_json::from_value(json!({
            "table": format!("{}.{table}", self.database),
            "fields": [
                { "column": "author", "type": "string", "as_name": "author", "person": "email" },
                { "column": "lines", "type": "int", "agg": "sum", "as_name": "lines" }
            ],
            "group_by": ["author"]
        }))
        .unwrap_or_else(|error| panic!("the fixture metric parses: {error}"))
    }

    async fn run(&self, tenant: Uuid) -> Vec<Vec<Value>> {
        let runner = self.runner(tenant);
        let compiled = self
            .metric("commits")
            .compile(runner.scope())
            .unwrap_or_else(|error| panic!("the metric compiles: {error}"));

        runner
            .run(&compiled)
            .await
            .unwrap_or_else(|error| panic!("the metric runs for {tenant}: {error}"))
            .rows
    }
}

#[tokio::test]
async fn a_tenant_reads_only_its_own_rows_and_its_own_person_for_a_shared_email() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };

    assert_eq!(
        stand.run(TENANT_A).await,
        vec![vec![json!("Ada of A"), json!(15)]]
    );
    assert_eq!(
        stand.run(TENANT_B).await,
        vec![vec![json!("Ada of B"), json!(100)]]
    );
    stand.drop_database().await;
}

#[tokio::test]
async fn a_tenant_holds_only_its_own_persons() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    let cases = [
        (TENANT_A, PERSON_A, true),
        (TENANT_A, PERSON_B, false),
        (TENANT_B, PERSON_B, true),
        (TENANT_B, PERSON_A, false),
    ];

    for (tenant, person, held) in cases {
        let found = stand
            .runner(tenant)
            .holds_person(PersonId::new(person))
            .await
            .unwrap_or_else(|error| panic!("the person lookup runs: {error}"));

        assert_eq!(found, held, "tenant {tenant} holds person {person}");
    }
    stand.drop_database().await;
}

#[tokio::test]
async fn the_server_keeps_a_read_to_its_tenant_without_the_compiler_predicate() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    let sql = format!(
        "SELECT lines FROM {}.commits ORDER BY lines",
        stand.database
    );

    for (tenant, lines) in [(TENANT_A, vec![5, 10]), (TENANT_B, vec![100])] {
        let rows = stand
            .runner(tenant)
            .page(&sql, &[])
            .await
            .unwrap_or_else(|error| panic!("the bare read runs for {tenant}: {error}"));
        let read: Vec<Value> = rows
            .into_iter()
            .filter_map(|mut row| row.remove("lines"))
            .collect();

        assert_eq!(
            read,
            lines
                .into_iter()
                .map(|line| json!(line))
                .collect::<Vec<_>>()
        );
    }
    stand.drop_database().await;
}

#[tokio::test]
async fn a_relation_without_the_tenant_column_is_refused_before_it_runs() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    let runner = stand.runner(TENANT_A);

    let refused = runner.engine_of(Some(&stand.database), "untenanted").await;
    let admitted = runner.engine_of(Some(&stand.database), "commits").await;

    assert!(
        matches!(refused, Err(MetricRunError::Untenanted(ref named)) if named.ends_with(".untenanted")),
        "{refused:?}"
    );
    assert!(admitted.is_ok(), "{admitted:?}");
    stand.drop_database().await;
}

#[tokio::test]
async fn the_server_refuses_a_relation_without_the_tenant_column_too() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    let runner = stand.runner(TENANT_A);
    let compiled = stand
        .metric("untenanted")
        .compile(runner.scope())
        .unwrap_or_else(|error| panic!("the metric compiles: {error}"));

    assert!(runner.run(&compiled).await.is_err());
    stand.drop_database().await;
}

#[tokio::test]
async fn a_metric_reads_the_materialized_and_alias_columns_of_its_tenant() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    let database = &stand.database;
    execute(
        &stand.client,
        &format!(
            "CREATE TABLE {database}.computed (insight_tenant_id UUID, lines Int32, \
             doubled Int32 MATERIALIZED lines * 2, tripled Int32 ALIAS lines * 3) \
             ENGINE = MergeTree ORDER BY insight_tenant_id"
        ),
    )
    .await;
    execute(
        &stand.client,
        &format!(
            "INSERT INTO {database}.computed (insight_tenant_id, lines) VALUES \
             ('{TENANT_A}', 5), ('{TENANT_B}', 100)"
        ),
    )
    .await;
    let runner = stand.runner(TENANT_A);
    let metric: MetricQuery = serde_json::from_value(json!({
        "table": format!("{database}.computed"),
        "fields": [
            { "column": "doubled", "type": "int", "agg": "sum", "as_name": "doubled" },
            { "column": "tripled", "type": "int", "agg": "sum", "as_name": "tripled" }
        ]
    }))
    .unwrap_or_else(|error| panic!("the fixture metric parses: {error}"));
    let compiled = metric
        .compile(runner.scope())
        .unwrap_or_else(|error| panic!("the metric compiles: {error}"));

    let rows = runner
        .run(&compiled)
        .await
        .unwrap_or_else(|error| panic!("the metric runs: {error}"))
        .rows;

    assert_eq!(rows, vec![vec![json!(10), json!(15)]]);
    stand.drop_database().await;
}
