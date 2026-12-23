use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use chrono::Utc;
use insight_external_sources::{
    ExternalSourceConfig, ExternalSourceProvider, ExternalSourceRegistry,
};
use serde_json::{Value, json};
use tower::ServiceExt as _;
use uuid::Uuid;

use crate::v3::api::AppState;
use crate::v3::chat::ChatClient;
use crate::v3::domain::access::PersonId;
use crate::v3::domain::access::TenantId;
use crate::v3::domain::definition::{
    DefinitionId, DefinitionKind, DefinitionLabel, Definitions as _,
};
use crate::v3::domain::drilldown::{Page, Records};
use crate::v3::domain::kinds::dataset::declaration::Declaration;
use crate::v3::domain::personal::{
    Direction, MetricFormat, PersonalMetric, PersonalSettings, PersonalSettingsStore as _,
};
use crate::v3::domain::query::metric_query::over::Over;
use crate::v3::domain::query::metric_query::{
    FieldLabel, MetricQuery, MetricRunner, People, PersonalRead, RecordKeys, RunResult,
    TableEngine, Warehouse,
};
use crate::v3::domain::query::time_window::{RequestedRange, Window};
use crate::v3::domain::record_link::RecordLinks;
use crate::v3::store::definitions::memory::MemoryDefinitions;
use crate::v3::store::identity::IdentityClient;
use crate::v3::window_live_tests::own_by_test_tenant;

const URL_VAR: &str = "INTEGRATION_TESTS_CLICKHOUSE_URL";
const DATASET_TABLE: &str = "ds_commits_1";

struct Stand {
    runner: MetricRunner,
    client: insight_clickhouse::Client,
    database: String,
}

async fn stand_or_skip() -> Option<Stand> {
    let url = std::env::var(URL_VAR).unwrap_or_default();
    if url.is_empty() {
        eprintln!("skipping: {URL_VAR} not set");
        return None;
    }

    let mut config = insight_clickhouse::Config::new(url, "default".to_owned());
    let user = std::env::var("INTEGRATION_TESTS_CLICKHOUSE_USER").unwrap_or_default();
    let password = std::env::var("INTEGRATION_TESTS_CLICKHOUSE_PASSWORD").unwrap_or_default();
    assert_eq!(
        user.is_empty(),
        password.is_empty(),
        "set both INTEGRATION_TESTS_CLICKHOUSE_USER and _PASSWORD, or neither"
    );
    if !user.is_empty() {
        config = config.with_auth(user, password);
    }

    let client = insight_clickhouse::Client::new(config);
    let database = format!("personal_{}", Uuid::now_v7().simple());
    execute(&client, &format!("CREATE DATABASE {database}")).await;
    execute(
        &client,
        &format!(
            "CREATE TABLE {database}.identity_persons (value_type String, \
             value_effective Nullable(String), person_id UUID, \
             created_at DateTime64(6, 'UTC')) ENGINE = MergeTree ORDER BY person_id"
        ),
    )
    .await;
    own_by_test_tenant(&client, &format!("{database}.identity_persons")).await;
    execute(
        &client,
        &format!(
            "CREATE TABLE {database}.observations (author_email String, \
             author_person_id String, measure_key String, value Int64, branch String, \
             observed_at DateTime) ENGINE = MergeTree ORDER BY observed_at"
        ),
    )
    .await;
    own_by_test_tenant(&client, &format!("{database}.observations")).await;

    Some(Stand {
        runner: Warehouse::for_tests(
            insight_clickhouse::Client::new(client.config().clone()),
            People::new(database.clone()),
        )
        .of(TenantId::TEST),
        client,
        database,
    })
}

impl Stand {
    async fn seed(&self) {
        let mut persons = Vec::new();
        for (seed, name) in [(1, "alice"), (2, "bob"), (3, "carol"), (4, "dave")] {
            persons.push(format!(
                "('display_name', '{} Example', toUUID('{}'), now64(6))",
                capitalized(name),
                person(seed)
            ));
        }
        for (seed, name) in [
            (1, "alice"),
            (2, "bob"),
            (3, "carol"),
            (4, "dave"),
            (5, "erin"),
        ] {
            persons.push(format!(
                "('email', '{name}@example.com', toUUID('{}'), now64(6))",
                person(seed)
            ));
        }
        execute(
            &self.client,
            &format!(
                "INSERT INTO {}.identity_persons \
                 (value_type, value_effective, person_id, created_at) VALUES {}",
                self.database,
                persons.join(", ")
            ),
        )
        .await;

        self.observe(&[
            (1, "alice", "lines", 10, "main", "2026-09-02 10:00:00"),
            (1, "alice", "lines", 5, "main", "2026-09-03 10:00:00"),
            (1, "alice", "lines", 100, "dev", "2026-09-03 11:00:00"),
            (1, "alice", "lines", 1000, "main", "2026-08-01 10:00:00"),
            (1, "alice", "gate_passed", 3, "main", "2026-09-04 10:00:00"),
            (1, "alice", "gate_runs", 4, "main", "2026-09-04 10:00:00"),
            (2, "bob", "lines", 7, "main", "2026-09-05 10:00:00"),
            (2, "bob", "gate_passed", 1, "main", "2026-09-05 10:00:00"),
            (2, "bob", "gate_runs", 2, "main", "2026-09-05 10:00:00"),
            (3, "carol", "lines", 50, "main", "2026-09-05 10:00:00"),
            (5, "erin", "lines", 9, "main", "2026-09-06 10:00:00"),
        ])
        .await;
    }

    async fn observe(&self, rows: &[(u128, &str, &str, i64, &str, &str)]) {
        let observations: Vec<String> = rows
            .iter()
            .map(|(seed, name, measure, value, branch, at)| {
                format!(
                    "('{name}@example.com', '{}', '{measure}', {value}, '{branch}', '{at}')",
                    person(*seed)
                )
            })
            .collect();
        execute(
            &self.client,
            &format!(
                "INSERT INTO {}.observations (author_email, author_person_id, measure_key, \
                 value, branch, observed_at) VALUES {}",
                self.database,
                observations.join(", ")
            ),
        )
        .await;
    }

    async fn seed_dataset(&self) {
        execute(
            &self.client,
            &format!(
                "CREATE TABLE {}.{DATASET_TABLE} (id UUID, table_name String, raw_data String, \
                 received_at DateTime64(3, 'UTC')) ENGINE = MergeTree \
                 ORDER BY (table_name, received_at, id)",
                self.database
            ),
        )
        .await;
        own_by_test_tenant(&self.client, &format!("{}.{DATASET_TABLE}", self.database)).await;

        let records: Vec<String> = [
            (1, 1, "alice", 10, "main", "2026-09-02 10:00:00"),
            (2, 1, "alice", 5, "main", "2026-09-03 10:00:00"),
            (3, 1, "alice", 100, "dev", "2026-09-03 11:00:00"),
            (4, 1, "alice", 1000, "main", "2026-08-01 10:00:00"),
            (5, 2, "bob", 7, "main", "2026-09-05 10:00:00"),
            (6, 3, "carol", 50, "main", "2026-09-05 10:00:00"),
            (7, 5, "erin", 9, "main", "2026-09-06 10:00:00"),
        ]
        .iter()
        .map(|(seed, author, name, lines, branch, at)| {
            let raw = json!({
                "author": format!("{name}@example.com"),
                "author_id": person(*author).to_string(),
                "lines": lines,
                "branch": branch,
                "merged_at": at
            });
            format!(
                "(toUUID('{}'), 'commits', '{raw}', now64(3))",
                record(*seed)
            )
        })
        .collect();
        execute(
            &self.client,
            &format!(
                "INSERT INTO {}.{DATASET_TABLE} (id, table_name, raw_data, received_at) VALUES {}",
                self.database,
                records.join(", ")
            ),
        )
        .await;
    }

    fn over<'a>(&'a self, declaration: &'a Declaration) -> Over<'a> {
        Over {
            declaration,
            database: &self.database,
            table: DATASET_TABLE,
        }
    }

    fn metric(&self, value_fields: &Value) -> MetricQuery {
        self.metric_by(
            json!({
                "column": "author_email", "type": "string", "as_name": "author", "person": "email"
            }),
            value_fields,
        )
    }

    fn metric_by(&self, person_field: Value, value_fields: &Value) -> MetricQuery {
        serde_json::from_value(self.body_by(person_field, value_fields))
            .unwrap_or_else(|error| panic!("the fixture metric parses: {error}"))
    }

    fn body_by(&self, person_field: Value, value_fields: &Value) -> Value {
        let mut fields = vec![person_field];
        fields.extend(value_fields.as_array().cloned().unwrap_or_default());

        json!({
            "database": self.database,
            "table": "observations",
            "time": { "column": "observed_at", "type": "datetime" },
            "fields": fields,
            "group_by": ["author"],
            "filters": [{ "column": "branch", "type": "string", "op": "eq", "value": "main" }]
        })
    }

    async fn served(&self, metric: &str, body: &Value) -> Router {
        let state = self.state(metric, body).await;

        crate::v3::api::personal_metrics::register_routes(
            Router::new(),
            &toolkit::api::OpenApiRegistryImpl::new(),
            &state,
        )
    }

    async fn state(&self, metric: &str, body: &Value) -> Arc<AppState> {
        Arc::new(self.app(metric, body).await)
    }

    async fn app(&self, metric: &str, body: &Value) -> AppState {
        let definitions = Arc::new(MemoryDefinitions::new());
        let id = DefinitionId::parse(metric)
            .unwrap_or_else(|error| panic!("`{metric}` is an id: {error}"));
        let label = DefinitionLabel::parse("Lines merged")
            .unwrap_or_else(|error| panic!("the label parses: {error}"));
        definitions
            .create(DefinitionKind::Metric, &id, &label, body)
            .await
            .unwrap_or_else(|error| panic!("the metric is stored: {error}"));
        definitions
            .set_personal(&id, Some(&personal_metric("lines")))
            .await
            .unwrap_or_else(|error| panic!("the settings are stored: {error}"));

        AppState::new(
            Warehouse::for_tests(
                insight_clickhouse::Client::new(self.client.config().clone()),
                People::new(self.database.clone()),
            ),
            definitions,
            ChatClient::keyless(),
            IdentityClient::fixed(true),
            crate::v3::api::Datasets::offline("http://offline.invalid"),
            crate::v3::store::catalog::Catalog::fixed(Vec::new()),
        )
    }

    async fn seed_issues(&self, rows: &[(&str, &str, &str, &str)]) {
        execute(
            &self.client,
            &format!(
                "CREATE TABLE {}.task_issue_state (data_source String, \
                 insight_source_id String, id_readable String, assignee_email String, \
                 closed_at DateTime) ENGINE = MergeTree ORDER BY closed_at",
                self.database
            ),
        )
        .await;
        own_by_test_tenant(&self.client, &format!("{}.task_issue_state", self.database)).await;

        let issues: Vec<String> = rows
            .iter()
            .map(|(source, reference, name, at)| {
                format!("('youtrack', '{source}', '{reference}', '{name}@example.com', '{at}')")
            })
            .collect();
        execute(
            &self.client,
            &format!(
                "INSERT INTO {}.task_issue_state (data_source, insight_source_id, id_readable, \
                 assignee_email, closed_at) VALUES {}",
                self.database,
                issues.join(", ")
            ),
        )
        .await;
    }

    fn issue_links(&self) -> RecordLinks {
        let sources = ExternalSourceRegistry::new(&[ExternalSourceConfig {
            id: "tracker-a".to_owned(),
            provider: ExternalSourceProvider::Youtrack,
            web_base_url: "https://tracker.example.com".to_owned(),
        }])
        .unwrap_or_else(|error| panic!("the source must be valid: {error}"));

        RecordLinks::new(sources, &self.database)
    }

    async fn run(
        &self,
        compiled: &crate::v3::domain::query::metric_query::CompiledQuery,
    ) -> RunResult {
        self.runner
            .run(compiled)
            .await
            .unwrap_or_else(|error| panic!("the personal query runs: {error}"))
    }

    async fn drop_database(&self) {
        execute(
            &self.client,
            &format!("DROP DATABASE IF EXISTS {}", self.database),
        )
        .await;
    }
}

async fn execute(client: &insight_clickhouse::Client, sql: &str) {
    client
        .system_query(sql)
        .execute()
        .await
        .unwrap_or_else(|error| panic!("`{sql}` runs: {error}"));
}

fn person(seed: u128) -> PersonId {
    PersonId::new(Uuid::from_u128(seed))
}

fn record(seed: u128) -> Uuid {
    Uuid::from_u128(0x0d00_0000 + seed)
}

fn commits_declaration() -> Declaration {
    serde_json::from_value(json!({
        "title": "Commits",
        "fields": [
            { "name": "author", "path": "author", "type": "string", "person": "email" },
            { "name": "author_id", "path": "author_id", "type": "string", "person": "id" },
            { "name": "lines", "path": "lines", "type": "int" },
            { "name": "branch", "path": "branch", "type": "string" },
            { "name": "merged_at", "path": "merged_at", "type": "datetime", "default_clock": true }
        ]
    }))
    .unwrap_or_else(|error| panic!("the declaration parses: {error}"))
}

fn dataset_metric(person_field: &str) -> MetricQuery {
    serde_json::from_value(json!({
        "dataset": "commits",
        "fields": [
            { "field": person_field, "type": "string", "as_name": "author" },
            { "field": "lines", "type": "int", "agg": "sum", "as_name": "lines" }
        ],
        "group_by": ["author"],
        "filters": [{ "field": "branch", "type": "string", "op": "eq", "value": "main" }]
    }))
    .unwrap_or_else(|error| panic!("the dataset metric parses: {error}"))
}

fn capitalized(name: &str) -> String {
    let mut letters = name.chars();

    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

fn personal_metric(value_field: &str) -> PersonalSettings {
    PersonalSettings {
        person_field: "author".to_owned(),
        value_field: value_field.to_owned(),
        unit: None,
        format: MetricFormat::Number,
        direction: Direction::HigherIsBetter,
        description: "Lines merged in the period".to_owned(),
        record_columns: None,
    }
}

fn september_week() -> Window {
    RequestedRange::parse("2026-09-01/2026-09-08")
        .and_then(|range| range.resolve(Utc::now()))
        .unwrap_or_else(|error| panic!("the window resolves: {error}"))
        .unbucketed()
}

fn lines() -> Value {
    json!([{
        "column": "value", "type": "int", "agg": "sum", "as_name": "lines",
        "when": [{ "column": "measure_key", "type": "string", "op": "eq", "value": "lines" }]
    }])
}

fn pass_rate() -> Value {
    json!([
        { "column": "value", "type": "int", "agg": "sum", "as_name": "passed",
          "when": [{ "column": "measure_key", "type": "string", "op": "eq",
                     "value": "gate_passed" }] },
        { "column": "value", "type": "int", "agg": "sum", "as_name": "runs",
          "when": [{ "column": "measure_key", "type": "string", "op": "eq",
                     "value": "gate_runs" }] },
        { "divide": ["passed", "runs"], "percent": true, "type": "float", "as_name": "pass_rate" }
    ])
}

fn by_person(result: &RunResult) -> Vec<(String, Value)> {
    assert_eq!(result.columns, ["person_id", "value"]);

    let mut rows: Vec<(String, Value)> = result
        .rows
        .iter()
        .map(|row| match row.as_slice() {
            [Value::String(id), value] => (id.clone(), value.clone()),
            other => panic!("a personal row is a person id and a value: {other:?}"),
        })
        .collect();
    rows.sort_by(|left, right| left.0.cmp(&right.0));

    rows
}

fn only_value(result: &RunResult) -> Value {
    assert_eq!(result.columns, ["value"]);

    match result.rows.as_slice() {
        [row] => row.first().cloned().unwrap_or(Value::Null),
        other => panic!("a team value is one row: {other:?}"),
    }
}

#[tokio::test]
async fn a_ratio_value_divides_each_persons_own_sums() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;
    let metric = stand.metric(&pass_rate());

    let personal = metric
        .personal_values(
            &personal_metric("pass_rate"),
            &[person(1), person(2)],
            &september_week(),
            stand.runner.scope(),
            TableEngine::MergeTree,
            None,
        )
        .unwrap_or_else(|error| panic!("the personal ratio compiles: {error}"));
    let team = metric
        .team_value(
            &personal_metric("pass_rate"),
            &[person(1), person(2)],
            &september_week(),
            stand.runner.scope(),
            TableEngine::MergeTree,
            None,
        )
        .unwrap_or_else(|error| panic!("the team ratio compiles: {error}"));

    assert_eq!(
        by_person(&stand.run(&personal).await),
        vec![
            (person(1).to_string(), json!(75)),
            (person(2).to_string(), json!(50)),
        ]
    );
    let together = only_value(&stand.run(&team).await)
        .as_f64()
        .unwrap_or_else(|| panic!("the team ratio is a number"));
    assert!((together - 400.0 / 6.0).abs() < 1e-9, "{together}");

    stand.drop_database().await;
}

#[tokio::test]
async fn a_person_without_a_display_name_still_has_a_value() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;
    let by_email = stand.metric(&lines());
    let by_id = stand.metric_by(
        json!({
            "column": "author_person_id", "type": "string", "as_name": "author", "person": "id"
        }),
        &lines(),
    );

    for metric in [&by_email, &by_id] {
        let compiled = metric
            .personal_values(
                &personal_metric("lines"),
                &[person(5)],
                &september_week(),
                stand.runner.scope(),
                TableEngine::MergeTree,
                None,
            )
            .unwrap_or_else(|error| panic!("the personal values compile: {error}"));

        assert_eq!(
            by_person(&stand.run(&compiled).await),
            vec![(person(5).to_string(), json!(9))]
        );
    }

    for (metric, shown) in [
        (&by_email, "erin@example.com".to_owned()),
        (&by_id, person(5).to_string()),
    ] {
        let records = metric
            .personal_records(
                &PersonalRead {
                    settings: &personal_metric("lines"),
                    person: person(5),
                    window: &september_week(),
                    keys: &RecordKeys::default(),
                },
                stand.runner.scope(),
                TableEngine::MergeTree,
                None,
            )
            .unwrap_or_else(|error| panic!("the personal records compile: {error}"));

        assert_eq!(
            stand.run(&records).await.rows,
            vec![vec![json!("2026-09-06 10:00:00"), json!(shown), json!(9)]]
        );
    }

    stand.drop_database().await;
}

#[tokio::test]
async fn a_person_with_two_emails_has_one_value_over_both() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;
    execute(
        &stand.client,
        &format!(
            "INSERT INTO {}.identity_persons \
             (value_type, value_effective, person_id, created_at) \
             VALUES ('email', 'alice.work@example.com', toUUID('{}'), now64(6))",
            stand.database,
            person(1)
        ),
    )
    .await;
    stand
        .observe(&[(1, "alice.work", "lines", 30, "main", "2026-09-04 10:00:00")])
        .await;

    let compiled = stand
        .metric(&lines())
        .personal_values(
            &personal_metric("lines"),
            &[person(1)],
            &september_week(),
            stand.runner.scope(),
            TableEngine::MergeTree,
            None,
        )
        .unwrap_or_else(|error| panic!("the personal values compile: {error}"));

    assert_eq!(
        by_person(&stand.run(&compiled).await),
        vec![(person(1).to_string(), json!(45))]
    );

    stand.drop_database().await;
}

#[tokio::test]
async fn a_team_average_is_the_average_over_every_row_of_its_persons() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;
    let metric = stand.metric(&json!([{
        "column": "value", "type": "int", "agg": "avg", "as_name": "average",
        "when": [{ "column": "measure_key", "type": "string", "op": "eq", "value": "lines" }]
    }]));
    let persons = [person(1), person(2)];

    let personal = metric
        .personal_values(
            &personal_metric("average"),
            &persons,
            &september_week(),
            stand.runner.scope(),
            TableEngine::MergeTree,
            None,
        )
        .unwrap_or_else(|error| panic!("the personal averages compile: {error}"));
    let team = metric
        .team_value(
            &personal_metric("average"),
            &persons,
            &september_week(),
            stand.runner.scope(),
            TableEngine::MergeTree,
            None,
        )
        .unwrap_or_else(|error| panic!("the team average compiles: {error}"));

    let averages: Vec<(String, Option<f64>)> = by_person(&stand.run(&personal).await)
        .into_iter()
        .map(|(id, value)| (id, value.as_f64()))
        .collect();
    assert_eq!(
        averages,
        vec![
            (person(1).to_string(), Some(7.5)),
            (person(2).to_string(), Some(7.0)),
        ]
    );
    let together = only_value(&stand.run(&team).await)
        .as_f64()
        .unwrap_or_else(|| panic!("the team average is a number"));
    assert!((together - 22.0 / 3.0).abs() < 1e-9, "{together}");

    stand.drop_database().await;
}

#[tokio::test]
async fn personal_records_of_a_ratio_list_only_the_rows_either_side_reads() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;

    let compiled = stand
        .metric(&pass_rate())
        .personal_records(
            &PersonalRead {
                settings: &personal_metric("pass_rate"),
                person: person(1),
                window: &september_week(),
                keys: &RecordKeys::default(),
            },
            stand.runner.scope(),
            TableEngine::MergeTree,
            None,
        )
        .unwrap_or_else(|error| panic!("the personal records compile: {error}"));
    let result = stand.run(&compiled).await;

    assert_eq!(result.columns, ["time", "author", "passed", "runs"]);
    let times: Vec<&Value> = result.rows.iter().filter_map(|row| row.first()).collect();
    assert_eq!(
        times,
        [&json!("2026-09-04 10:00:00"), &json!("2026-09-04 10:00:00")]
    );

    stand.drop_database().await;
}

#[tokio::test]
async fn a_team_with_no_rows_answers_null_for_every_aggregate() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;
    let mut fields = vec![json!({ "agg": "count", "type": "int", "as_name": "counted" })];
    for agg in ["sum", "min", "max", "avg"] {
        fields.push(json!({ "column": "value", "type": "int", "agg": agg, "as_name": agg }));
    }
    fields.extend(pass_rate().as_array().cloned().unwrap_or_default());
    let metric = stand.metric(&Value::Array(fields));

    for value_field in ["counted", "sum", "min", "max", "avg", "pass_rate"] {
        let compiled = metric
            .team_value(
                &personal_metric(value_field),
                &[person(4)],
                &september_week(),
                stand.runner.scope(),
                TableEngine::MergeTree,
                None,
            )
            .unwrap_or_else(|error| panic!("the team value compiles: {error}"));

        assert_eq!(
            only_value(&stand.run(&compiled).await),
            Value::Null,
            "{value_field}"
        );
    }

    stand.drop_database().await;
}

#[tokio::test]
async fn the_values_route_answers_each_person_and_team_from_the_rows() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;
    let body = stand.body_by(
        json!({
            "column": "author_email", "type": "string", "as_name": "author", "person": "email"
        }),
        &lines(),
    );
    let router = stand.served("lines_merged", &body).await;
    let asked = json!({
        "metrics": ["lines_merged"],
        "person_ids": [person(1).to_string(), person(2).to_string(), person(4).to_string()],
        "teams": [{ "id": "pair", "person_ids": [person(1).to_string(), person(2).to_string()] }],
        "from": "2026-09-01",
        "to": "2026-09-08"
    });
    let request = Request::builder()
        .method("POST")
        .uri("/v1/personal-metrics/values")
        .header(header::AUTHORIZATION, format!("Bearer {}", person(9)))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(asked.to_string()))
        .unwrap_or_else(|error| panic!("the request is valid: {error}"));

    let response = router
        .oneshot(request)
        .await
        .unwrap_or_else(|error| panic!("the route answers: {error}"));
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap_or_else(|error| panic!("the answer is readable: {error}"));
    let answer: Value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|error| panic!("the answer is JSON: {error}"));

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer,
        json!({
            "values": [
                { "metric": "lines_merged", "person_id": person(1).to_string(), "value": 15 },
                { "metric": "lines_merged", "person_id": person(2).to_string(), "value": 7 },
                { "metric": "lines_merged", "person_id": person(4).to_string(), "value": null }
            ],
            "teams": [{ "metric": "lines_merged", "team": "pair", "value": 22 }],
            "errors": []
        })
    );

    stand.drop_database().await;
}

fn times(page: &Page) -> Vec<&str> {
    page.rows
        .iter()
        .map(|row| {
            row.values
                .get("time")
                .and_then(Value::as_str)
                .unwrap_or_default()
        })
        .collect()
}

#[tokio::test]
async fn the_records_of_a_person_come_newest_first_one_page_at_a_time() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;
    stand
        .observe(&[(1, "alice", "lines", 20, "main", "2026-09-06 10:00:00")])
        .await;
    let body = stand.body_by(
        json!({
            "column": "author_email", "type": "string", "as_name": "author", "person": "email"
        }),
        &lines(),
    );
    let state = stand.state("lines_merged", &body).await;
    let held = PersonalMetric {
        id: "lines_merged".to_owned(),
        name: "Lines merged".to_owned(),
        settings: personal_metric("lines"),
        body,
    };
    let page = |cursor: Option<String>| Records {
        person: person(1),
        window: september_week(),
        search: None,
        cursor,
        limit: 2,
    };

    let first = state
        .of(crate::v3::domain::access::TenantId::TEST)
        .drilldowns()
        .records(&held, &page(None))
        .await
        .unwrap_or_else(|error| panic!("the first page reads: {error}"));
    let second = state
        .of(crate::v3::domain::access::TenantId::TEST)
        .drilldowns()
        .records(&held, &page(first.next_cursor.clone()))
        .await
        .unwrap_or_else(|error| panic!("the second page reads: {error}"));

    assert_eq!(
        times(&first),
        ["2026-09-06 10:00:00", "2026-09-03 10:00:00"]
    );
    assert!(first.next_cursor.is_some());
    assert_eq!(times(&second), ["2026-09-02 10:00:00"]);
    assert_eq!(second.next_cursor, None);

    stand.drop_database().await;
}

fn named_and_linked<'a>(page: &'a Page, named: &str) -> Vec<(&'a str, Option<&'a str>)> {
    page.rows
        .iter()
        .map(|row| {
            let name = row
                .values
                .get(named)
                .and_then(Value::as_str)
                .unwrap_or_default();

            (name, row.link.as_deref())
        })
        .collect()
}

#[tokio::test]
async fn the_records_over_a_linked_table_name_each_record_and_link_it_page_by_page() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;
    stand
        .seed_issues(&[
            ("tracker-a", "EX-0", "alice", "2026-08-01 10:00:00"),
            ("tracker-a", "EX-1", "alice", "2026-09-02 10:00:00"),
            ("tracker-z", "EX-2", "alice", "2026-09-04 10:00:00"),
            ("tracker-a", "EX-4", "bob", "2026-09-05 10:00:00"),
            ("tracker-a", "EX-3", "alice", "2026-09-06 10:00:00"),
        ])
        .await;
    let body = json!({
        "database": stand.database,
        "table": "task_issue_state",
        "time": { "column": "closed_at", "type": "datetime" },
        "fields": [
            { "column": "assignee_email", "type": "string", "as_name": "author", "person": "email" },
            { "agg": "count", "type": "int", "as_name": "closed" }
        ],
        "group_by": ["author"]
    });
    let state = stand
        .app("issues_closed", &body)
        .await
        .with_record_links(stand.issue_links());
    let held = PersonalMetric {
        id: "issues_closed".to_owned(),
        name: "Issues closed".to_owned(),
        settings: personal_metric("closed"),
        body,
    };
    let page = |cursor: Option<String>| Records {
        person: person(1),
        window: september_week(),
        search: None,
        cursor,
        limit: 2,
    };

    let first = state
        .of(crate::v3::domain::access::TenantId::TEST)
        .drilldowns()
        .records(&held, &page(None))
        .await
        .unwrap_or_else(|error| panic!("the first page reads: {error}"));
    let second = state
        .of(crate::v3::domain::access::TenantId::TEST)
        .drilldowns()
        .records(&held, &page(first.next_cursor.clone()))
        .await
        .unwrap_or_else(|error| panic!("the second page reads: {error}"));

    let keys: Vec<&str> = first
        .columns
        .iter()
        .map(|column| column.key.as_str())
        .collect();
    assert_eq!(keys, ["time", "issue", "author"]);
    assert_eq!(
        named_and_linked(&first, "issue"),
        [
            ("EX-3", Some("https://tracker.example.com/issue/EX-3")),
            ("EX-2", None)
        ]
    );
    assert!(first.next_cursor.is_some());
    assert_eq!(
        named_and_linked(&second, "issue"),
        [("EX-1", Some("https://tracker.example.com/issue/EX-1"))]
    );
    assert_eq!(second.next_cursor, None);
    for row in first.rows.iter().chain(&second.rows) {
        let mut shown: Vec<&str> = row.values.keys().map(String::as_str).collect();
        shown.sort_unstable();
        assert_eq!(
            shown,
            ["author", "issue", "time"],
            "should show no carried key"
        );
    }

    stand.drop_database().await;
}

#[tokio::test]
async fn the_records_with_record_columns_show_the_reference_those_columns_and_the_date() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;
    stand
        .seed_issues(&[
            ("tracker-a", "EX-1", "alice", "2026-09-02 10:00:00"),
            ("tracker-z", "EX-2", "alice", "2026-09-04 10:00:00"),
            ("tracker-a", "EX-3", "alice", "2026-09-06 10:00:00"),
        ])
        .await;
    let body = json!({
        "database": stand.database,
        "table": "task_issue_state",
        "time": { "column": "closed_at", "type": "datetime" },
        "fields": [
            { "column": "assignee_email", "type": "string", "as_name": "author", "person": "email" },
            { "agg": "count", "type": "int", "as_name": "closed" }
        ],
        "group_by": ["author"]
    });
    let state = stand
        .app("issues_closed", &body)
        .await
        .with_record_links(stand.issue_links());
    let mut settings = personal_metric("closed");
    settings.record_columns = serde_json::from_value(json!([
        { "key": "source", "column": "insight_source_id", "type": "string", "label": "Source" }
    ]))
    .unwrap_or_else(|error| panic!("the record columns parse: {error}"));
    let held = PersonalMetric {
        id: "issues_closed".to_owned(),
        name: "Issues closed".to_owned(),
        settings,
        body,
    };
    let page = |cursor: Option<String>| Records {
        person: person(1),
        window: september_week(),
        search: None,
        cursor,
        limit: 2,
    };

    let first = state
        .of(crate::v3::domain::access::TenantId::TEST)
        .drilldowns()
        .records(&held, &page(None))
        .await
        .unwrap_or_else(|error| panic!("the first page reads: {error}"));
    let second = state
        .of(crate::v3::domain::access::TenantId::TEST)
        .drilldowns()
        .records(&held, &page(first.next_cursor.clone()))
        .await
        .unwrap_or_else(|error| panic!("the second page reads: {error}"));

    let shown: Vec<(&str, Option<&str>)> = first
        .columns
        .iter()
        .map(|column| {
            (
                column.key.as_str(),
                column.label.as_ref().map(FieldLabel::as_str),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("ref", Some("Ref")),
            ("source", Some("Source")),
            ("time", Some("Date"))
        ]
    );
    assert_eq!(
        named_and_linked(&first, "ref"),
        [
            ("EX-3", Some("https://tracker.example.com/issue/EX-3")),
            ("EX-2", None)
        ]
    );
    assert_eq!(
        named_and_linked(&second, "ref"),
        [("EX-1", Some("https://tracker.example.com/issue/EX-1"))]
    );
    assert_eq!(second.next_cursor, None);
    assert_eq!(
        first.rows[1].values.get("source").and_then(Value::as_str),
        Some("tracker-z")
    );
    for row in first.rows.iter().chain(&second.rows) {
        let mut keys: Vec<&str> = row.values.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["ref", "source", "time"]);
    }

    stand.drop_database().await;
}

#[tokio::test]
async fn a_record_search_keeps_the_rows_that_hold_the_text_in_a_shown_column() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;
    stand
        .observe(&[(1, "alice", "lines", 20, "main", "2026-09-06 10:00:00")])
        .await;
    let body = stand.body_by(
        json!({
            "column": "author_email", "type": "string", "as_name": "author", "person": "email"
        }),
        &lines(),
    );
    let state = stand.state("lines_merged", &body).await;
    let held = PersonalMetric {
        id: "lines_merged".to_owned(),
        name: "Lines merged".to_owned(),
        settings: personal_metric("lines"),
        body,
    };
    let found = |search: &str, limit: usize, cursor: Option<String>| Records {
        person: person(1),
        window: september_week(),
        search: Some(search.to_owned()),
        cursor,
        limit,
    };
    let read = async |asked: Records| {
        state
            .of(crate::v3::domain::access::TenantId::TEST)
            .drilldowns()
            .records(&held, &asked)
            .await
            .unwrap_or_else(|error| panic!("the page reads: {error}"))
    };

    let by_clock = read(found("09-03", 10, None)).await;
    let by_name = read(found("ALICE", 2, None)).await;
    let by_name_next = read(found("ALICE", 2, by_name.next_cursor.clone())).await;
    let by_nothing = read(found("no such text", 10, None)).await;

    assert_eq!(times(&by_clock), ["2026-09-03 10:00:00"]);
    assert_eq!(by_clock.next_cursor, None);
    assert_eq!(
        times(&by_name),
        ["2026-09-06 10:00:00", "2026-09-03 10:00:00"]
    );
    assert_eq!(times(&by_name_next), ["2026-09-02 10:00:00"]);
    assert_eq!(by_name_next.next_cursor, None);
    assert!(by_nothing.rows.is_empty());

    stand.drop_database().await;
}

#[tokio::test]
async fn the_records_route_lists_a_persons_rows_newest_first() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;
    stand
        .observe(&[(1, "alice", "lines", 20, "main", "2026-09-06 10:00:00")])
        .await;
    let body = stand.body_by(
        json!({
            "column": "author_email", "type": "string", "as_name": "author", "person": "email"
        }),
        &lines(),
    );
    let router = stand.served("lines_merged", &body).await;
    let asked =
        json!({ "person_id": person(1).to_string(), "from": "2026-09-01", "to": "2026-09-08" });
    let request = Request::builder()
        .method("POST")
        .uri("/v1/personal-metrics/lines_merged/records")
        .header(header::AUTHORIZATION, format!("Bearer {}", person(9)))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(asked.to_string()))
        .unwrap_or_else(|error| panic!("the request is valid: {error}"));

    let response = router
        .oneshot(request)
        .await
        .unwrap_or_else(|error| panic!("the route answers: {error}"));
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap_or_else(|error| panic!("the answer is readable: {error}"));
    let answer: Value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|error| panic!("the answer is JSON: {error}"));

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer["rows"],
        json!([
            { "values": { "time": "2026-09-06 10:00:00", "author": "Alice Example", "lines": 20 } },
            { "values": { "time": "2026-09-03 10:00:00", "author": "Alice Example", "lines": 5 } },
            { "values": { "time": "2026-09-02 10:00:00", "author": "Alice Example", "lines": 10 } }
        ])
    );
    assert_eq!(answer["next_cursor"], Value::Null);

    stand.drop_database().await;
}

#[tokio::test]
async fn personal_and_team_values_over_a_dataset_read_the_declared_person_and_clock() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;
    stand.seed_dataset().await;
    let declaration = commits_declaration();

    for (person_field, persons, expected) in [
        (
            "author",
            vec![person(1), person(2), person(4)],
            vec![
                (person(1).to_string(), json!(15)),
                (person(2).to_string(), json!(7)),
            ],
        ),
        (
            "author_id",
            vec![person(1), person(2), person(5)],
            vec![
                (person(1).to_string(), json!(15)),
                (person(2).to_string(), json!(7)),
                (person(5).to_string(), json!(9)),
            ],
        ),
    ] {
        let metric = dataset_metric(person_field);
        let compiled = metric
            .personal_values(
                &personal_metric("lines"),
                &persons,
                &september_week(),
                stand.runner.scope(),
                TableEngine::Other,
                Some(stand.over(&declaration)),
            )
            .unwrap_or_else(|error| panic!("the personal values compile: {error}"));
        let team = metric
            .team_value(
                &personal_metric("lines"),
                &[person(1), person(2)],
                &september_week(),
                stand.runner.scope(),
                TableEngine::Other,
                Some(stand.over(&declaration)),
            )
            .unwrap_or_else(|error| panic!("the team value compiles: {error}"));

        assert_eq!(
            by_person(&stand.run(&compiled).await),
            expected,
            "{person_field}"
        );
        assert_eq!(
            only_value(&stand.run(&team).await),
            json!(22),
            "{person_field}"
        );
    }

    stand.drop_database().await;
}

#[tokio::test]
async fn personal_records_over_a_dataset_carry_each_records_id() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;
    stand.seed_dataset().await;
    let declaration = commits_declaration();

    let compiled = dataset_metric("author")
        .personal_records(
            &PersonalRead {
                settings: &personal_metric("lines"),
                person: person(1),
                window: &september_week(),
                keys: &RecordKeys::default(),
            },
            stand.runner.scope(),
            TableEngine::Other,
            Some(stand.over(&declaration)),
        )
        .unwrap_or_else(|error| panic!("the personal records compile: {error}"));
    let result = stand.run(&compiled).await;

    assert_eq!(
        result.columns,
        ["time", "author", "lines", "__drilldown_record"]
    );
    let mut rows = result.rows.clone();
    rows.sort_by_key(|row| row.first().map(Value::to_string));
    assert_eq!(
        rows,
        vec![
            vec![
                json!("2026-09-02 10:00:00.000"),
                json!("Alice Example"),
                json!(10),
                json!(record(1).to_string())
            ],
            vec![
                json!("2026-09-03 10:00:00.000"),
                json!("Alice Example"),
                json!(5),
                json!(record(2).to_string())
            ],
        ]
    );

    stand.drop_database().await;
}

#[tokio::test]
async fn personal_values_by_person_id_answer_each_person_asked_for() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;
    let by_id = stand.metric_by(
        json!({
            "column": "author_person_id", "type": "string", "as_name": "author", "person": "id"
        }),
        &lines(),
    );

    let compiled = by_id
        .personal_values(
            &personal_metric("lines"),
            &[person(1), person(2), person(3), person(4)],
            &september_week(),
            stand.runner.scope(),
            TableEngine::MergeTree,
            None,
        )
        .unwrap_or_else(|error| panic!("the personal values compile: {error}"));

    assert_eq!(
        by_person(&stand.run(&compiled).await),
        vec![
            (person(1).to_string(), json!(15)),
            (person(2).to_string(), json!(7)),
            (person(3).to_string(), json!(50)),
        ]
    );

    stand.drop_database().await;
}

#[tokio::test]
async fn an_admin_run_shows_each_person_read_by_id_once_by_name() {
    let Some(stand) = stand_or_skip().await else {
        return;
    };
    stand.seed().await;
    let by_id = stand.metric_by(
        json!({
            "column": "author_person_id", "type": "string", "as_name": "author", "person": "id"
        }),
        &lines(),
    );

    let compiled = by_id
        .compile_window(
            stand.runner.scope(),
            &september_week(),
            TableEngine::MergeTree,
            None,
        )
        .unwrap_or_else(|error| panic!("the admin run compiles: {error}"));
    let result = stand.run(&compiled).await;

    assert_eq!(result.columns, ["author", "lines"]);
    let mut rows = result.rows.clone();
    rows.sort_by_key(|row| row.first().map(Value::to_string));
    assert_eq!(
        rows,
        vec![
            vec![json!(person(5).to_string()), json!(9)],
            vec![json!("Alice Example"), json!(15)],
            vec![json!("Bob Example"), json!(7)],
            vec![json!("Carol Example"), json!(50)],
        ]
    );

    stand.drop_database().await;
}
