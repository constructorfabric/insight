use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::v3::domain::query::metric_query::TableEngine;
use crate::v3::domain::query::metric_query::{MetricQuery, MetricRunner, People, RunResult};
use crate::v3::domain::query::time_window::{Grain, Period, WindowRequest, moment};
use crate::v3::domain::query::undated::UndatedCount;

const URL_VAR: &str = "INTEGRATION_TESTS_CLICKHOUSE_URL";

struct Stand {
    runner: MetricRunner,
    client: insight_clickhouse::Client,
    table: String,
}

async fn stand_or_skip(schema: &str) -> Option<Stand> {
    let client = live_client()?;
    let table = format!("window_{}", Uuid::now_v7().simple());
    execute(&client, &format!("CREATE TABLE {table} {schema}")).await;
    own_by_test_tenant(&client, &table).await;

    Some(Stand {
        runner: MetricRunner::for_tests(
            insight_clickhouse::Client::new(client.config().clone()),
            People::new("identity"),
        ),
        client,
        table,
    })
}

pub(crate) fn live_client() -> Option<insight_clickhouse::Client> {
    let url = std::env::var(URL_VAR).unwrap_or_default();
    if url.is_empty() {
        eprintln!("skipping: {URL_VAR} not set");
        return None;
    }

    let database = std::env::var("INTEGRATION_TESTS_CLICKHOUSE_DATABASE").unwrap_or_default();
    let mut config = insight_clickhouse::Config::new(
        url,
        if database.is_empty() {
            "default".to_owned()
        } else {
            database
        },
    );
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

    Some(insight_clickhouse::Client::new(config))
}

impl Stand {
    async fn insert(&self, columns: &str, rows: &[&str]) {
        let values = rows.join(", ");
        execute(
            &self.client,
            &format!("INSERT INTO {} ({columns}) VALUES {values}", self.table),
        )
        .await;
    }

    fn metric(&self, body: &Value) -> MetricQuery {
        let mut body = body.clone();
        body["table"] = Value::String(self.table.clone());

        serde_json::from_value(body)
            .unwrap_or_else(|error| panic!("the fixture metric parses: {error}"))
    }

    async fn answer(
        &self,
        metric: &MetricQuery,
        request: &WindowRequest,
        engine: TableEngine,
    ) -> (RunResult, UndatedCount) {
        let undated = match metric
            .undated_query(engine, None, self.runner.scope())
            .unwrap_or_else(|error| panic!("the undated count compiles: {error}"))
        {
            Some(query) => self
                .runner
                .undated(&query)
                .await
                .unwrap_or_else(|error| panic!("the undated count reads: {error}")),
            None => UndatedCount::default(),
        };

        let window = request
            .resolve(Utc::now())
            .unwrap_or_else(|error| panic!("the window resolves: {error}"));
        let compiled = metric
            .compile_window(self.runner.scope(), &window, engine, None)
            .unwrap_or_else(|error| panic!("the metric compiles: {error}"));
        let result = self
            .runner
            .run(&compiled)
            .await
            .unwrap_or_else(|error| panic!("the metric runs: {error}"));

        (result, undated)
    }

    async fn every_row(&self, metric: &MetricQuery) -> RunResult {
        let compiled = metric
            .compile(self.runner.scope())
            .unwrap_or_else(|error| panic!("the metric compiles: {error}"));

        self.runner
            .run(&compiled)
            .await
            .unwrap_or_else(|error| panic!("the metric runs: {error}"))
    }

    async fn drop_table(&self) {
        execute(
            &self.client,
            &format!("DROP TABLE IF EXISTS {}", self.table),
        )
        .await;
    }
}

pub(crate) const TEST_TENANT: &str = "7e570000-0000-4000-8000-000000000001";

// INVARIANT: a scoped read refuses a relation without `insight_tenant_id`. A
// MATERIALIZED column keeps the positional `INSERT ... VALUES` of a fixture valid.
pub(crate) async fn own_by_test_tenant(client: &insight_clickhouse::Client, table: &str) {
    execute(
        client,
        &format!(
            "ALTER TABLE {table} ADD COLUMN insight_tenant_id UUID MATERIALIZED toUUID('{TEST_TENANT}')"
        ),
    )
    .await;
}

pub(crate) async fn execute(client: &insight_clickhouse::Client, sql: &str) {
    client
        .system_query(sql)
        .execute()
        .await
        .unwrap_or_else(|error| panic!("`{sql}` runs: {error}"));
}

fn counted(metric: &Value) -> Value {
    let mut metric = metric.clone();
    metric["fields"] = json!([{ "agg": "count", "type": "int", "as_name": "total" }]);
    metric
}

fn request(range: &str, bucketed: Option<bool>) -> WindowRequest {
    WindowRequest::parse(Some(range), bucketed)
        .unwrap_or_else(|error| panic!("`{range}` parses: {error}"))
}

fn pairs(result: &RunResult) -> Vec<(String, String)> {
    result
        .rows
        .iter()
        .map(|row| {
            let cell = |index: usize| match row.get(index) {
                Some(Value::String(text)) => text.clone(),
                Some(value) => value.to_string(),
                None => String::new(),
            };

            (cell(0), cell(1))
        })
        .collect()
}

fn stamp(instant: chrono::DateTime<Utc>) -> String {
    format!(
        "(toDateTime('{}', 'UTC'))",
        instant.format("%Y-%m-%d %H:%M:%S")
    )
}

fn totals(result: &RunResult) -> Vec<String> {
    result
        .rows
        .iter()
        .map(|row| match row.first() {
            Some(Value::String(text)) => text.clone(),
            Some(value) => value.to_string(),
            None => String::new(),
        })
        .collect()
}

#[tokio::test]
async fn a_day_bucket_holds_the_rows_of_its_own_day() {
    let Some(stand) =
        stand_or_skip("(occurred_at DateTime) ENGINE = MergeTree ORDER BY occurred_at").await
    else {
        return;
    };
    stand
        .insert(
            "occurred_at",
            &[
                "('2026-09-01 04:00:00')",
                "('2026-09-01 22:00:00')",
                "('2026-09-02 09:00:00')",
            ],
        )
        .await;

    let metric = stand.metric(&counted(&json!({ "time": { "column": "occurred_at" } })));
    let (result, _) = stand
        .answer(
            &metric,
            &request("2026-09-01/2026-09-03", None),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(
        pairs(&result),
        vec![
            ("2026-09-01 00:00:00".to_owned(), "2".to_owned()),
            ("2026-09-02 00:00:00".to_owned(), "1".to_owned()),
        ]
    );

    stand.drop_table().await;
}

#[tokio::test]
async fn a_row_on_the_boundary_belongs_to_the_window_that_starts_there() {
    let Some(stand) =
        stand_or_skip("(occurred_at DateTime) ENGINE = MergeTree ORDER BY occurred_at").await
    else {
        return;
    };
    stand
        .insert(
            "occurred_at",
            &["('2026-09-01 00:00:00')", "('2026-09-02 00:00:00')"],
        )
        .await;

    let metric = stand.metric(&counted(&json!({ "time": { "column": "occurred_at" } })));
    let (first, _) = stand
        .answer(
            &metric,
            &request("2026-09-01/2026-09-02", Some(false)),
            TableEngine::MergeTree,
        )
        .await;
    let (second, _) = stand
        .answer(
            &metric,
            &request("2026-09-02/2026-09-03", Some(false)),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(totals(&first), vec!["1".to_owned()]);
    assert_eq!(totals(&second), vec!["1".to_owned()]);

    stand.drop_table().await;
}

#[tokio::test]
async fn rows_carrying_no_clock_are_left_out_of_the_window_and_counted() {
    let Some(stand) =
        stand_or_skip("(occurred_at Nullable(DateTime)) ENGINE = MergeTree ORDER BY tuple()").await
    else {
        return;
    };
    stand
        .insert(
            "occurred_at",
            &[
                "('2026-09-01 10:00:00')",
                "('2026-09-02 10:00:00')",
                "(NULL)",
                "(NULL)",
            ],
        )
        .await;

    let metric = stand.metric(&counted(&json!({ "time": { "column": "occurred_at" } })));
    let (result, undated) = stand
        .answer(
            &metric,
            &request("inf", Some(false)),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(totals(&result), vec!["2".to_owned()]);
    assert_eq!(undated.count(), 2);

    stand.drop_table().await;
}

#[tokio::test]
async fn an_empty_source_answers_no_rows() {
    let Some(stand) =
        stand_or_skip("(occurred_at DateTime) ENGINE = MergeTree ORDER BY occurred_at").await
    else {
        return;
    };

    let metric = stand.metric(&counted(&json!({ "time": { "column": "occurred_at" } })));
    let (result, _) = stand
        .answer(&metric, &request("P7D", None), TableEngine::MergeTree)
        .await;

    assert!(result.rows.is_empty(), "{:?}", result.rows);

    stand.drop_table().await;
}

#[tokio::test]
async fn a_replacing_table_counts_each_key_once() {
    let Some(stand) = stand_or_skip(
        "(id UInt64, occurred_at DateTime, version UInt64) \
         ENGINE = ReplacingMergeTree(version) ORDER BY id",
    )
    .await
    else {
        return;
    };
    // A part is deduplicated as it is written, so two versions of one key
    // must arrive in separate inserts and stay in separate parts.
    execute(
        &stand.client,
        &format!("SYSTEM STOP MERGES {}", stand.table),
    )
    .await;
    stand
        .insert(
            "id, occurred_at, version",
            &[
                "(1, '2026-09-01 10:00:00', 1)",
                "(2, '2026-09-01 11:00:00', 1)",
            ],
        )
        .await;
    stand
        .insert(
            "id, occurred_at, version",
            &["(1, '2026-09-01 10:00:00', 2)"],
        )
        .await;

    let metric = stand.metric(&counted(&json!({ "time": { "column": "occurred_at" } })));
    let (deduplicated, _) = stand
        .answer(
            &metric,
            &request("inf", Some(false)),
            TableEngine::ReplacingMergeTree,
        )
        .await;
    let (raw, _) = stand
        .answer(
            &metric,
            &request("inf", Some(false)),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(totals(&deduplicated), vec!["2".to_owned()]);
    assert_eq!(totals(&raw), vec!["3".to_owned()]);

    stand.drop_table().await;
}

#[tokio::test]
async fn a_millisecond_short_of_the_end_is_still_inside_the_window() {
    let Some(stand) =
        stand_or_skip("(occurred_at DateTime64(3)) ENGINE = MergeTree ORDER BY occurred_at").await
    else {
        return;
    };
    stand
        .insert(
            "occurred_at",
            &["('2026-09-01 23:59:59.999')", "('2026-09-02 00:00:00.000')"],
        )
        .await;

    let metric = stand.metric(&counted(&json!({ "time": { "column": "occurred_at" } })));
    let (result, _) = stand
        .answer(
            &metric,
            &request("2026-09-01/2026-09-02", Some(false)),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(totals(&result), vec!["1".to_owned()]);

    stand.drop_table().await;
}

#[tokio::test]
async fn a_clock_inside_an_ingested_payload_windows_the_same_way() {
    let Some(stand) = stand_or_skip("(raw_data String) ENGINE = MergeTree ORDER BY tuple()").await
    else {
        return;
    };
    stand
        .insert(
            "raw_data",
            &[
                "('{\"committed_at\": \"2026-09-01 08:00:00\"}')",
                "('{\"committed_at\": \"2026-09-02 08:00:00\"}')",
                "('{\"other\": 1}')",
            ],
        )
        .await;

    let metric = stand.metric(&counted(&json!({ "time": { "json": "committed_at" } })));
    let (result, undated) = stand
        .answer(
            &metric,
            &request("2026-09-01/2026-09-02", Some(false)),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(totals(&result), vec!["1".to_owned()]);
    assert_eq!(undated.count(), 1);

    stand.drop_table().await;
}

#[tokio::test]
async fn a_rolling_window_holds_what_happened_since_and_drops_what_did_not() {
    let Some(stand) =
        stand_or_skip("(occurred_at DateTime) ENGINE = MergeTree ORDER BY occurred_at").await
    else {
        return;
    };
    let now = Utc::now();
    let inside = stamp(now - chrono::TimeDelta::hours(1));
    let older = stamp(now - chrono::TimeDelta::days(20));
    stand
        .insert("occurred_at", &[inside.as_str(), older.as_str()])
        .await;

    let metric = stand.metric(&counted(&json!({ "time": { "column": "occurred_at" } })));
    let (result, _) = stand
        .answer(
            &metric,
            &request("P7D", Some(false)),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(totals(&result), vec!["1".to_owned()]);

    stand.drop_table().await;
}

#[tokio::test]
async fn a_row_dated_ahead_of_the_clock_is_outside_a_rolling_window() {
    let Some(stand) =
        stand_or_skip("(occurred_at DateTime) ENGINE = MergeTree ORDER BY occurred_at").await
    else {
        return;
    };
    let now = Utc::now();
    let past = stamp(now - chrono::TimeDelta::hours(1));
    let ahead = stamp(now + chrono::TimeDelta::days(3));
    stand
        .insert("occurred_at", &[past.as_str(), ahead.as_str()])
        .await;

    let metric = stand.metric(&counted(&json!({ "time": { "column": "occurred_at" } })));
    let (result, _) = stand
        .answer(
            &metric,
            &request("P7D", Some(false)),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(totals(&result), vec!["1".to_owned()]);

    stand.drop_table().await;
}

#[tokio::test]
async fn an_undated_count_sees_only_the_rows_the_filters_keep() {
    let Some(stand) = stand_or_skip(
        "(repo String, occurred_at Nullable(DateTime)) ENGINE = MergeTree ORDER BY repo",
    )
    .await
    else {
        return;
    };
    stand
        .insert(
            "repo, occurred_at",
            &["('one', NULL)", "('two', NULL)", "('two', NULL)"],
        )
        .await;

    let metric = stand.metric(&counted(&json!({
        "time": { "column": "occurred_at" },
        "filters": [{ "column": "repo", "type": "string", "op": "eq", "value": "one" }]
    })));
    let (_, undated) = stand
        .answer(&metric, &request("P7D", None), TableEngine::MergeTree)
        .await;

    assert_eq!(undated.count(), 1);

    stand.drop_table().await;
}

#[tokio::test]
async fn a_window_bound_keeps_the_millisecond_it_was_cut_on() {
    let Some(stand) =
        stand_or_skip("(occurred_at DateTime64(3)) ENGINE = MergeTree ORDER BY occurred_at").await
    else {
        return;
    };
    stand
        .insert(
            "occurred_at",
            &[
                "('2026-09-01 00:00:00.000')",
                "('2026-09-01 00:00:00.500')",
                "('2026-09-08 00:00:00.000')",
            ],
        )
        .await;

    let metric = stand.metric(&counted(&json!({ "time": { "column": "occurred_at" } })));
    let (result, _) = stand
        .answer(
            &metric,
            &request("2026-09-01/2026-09-08", Some(false)),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(totals(&result), vec!["2".to_owned()]);

    stand.drop_table().await;
}

#[tokio::test]
async fn an_array_selector_reads_a_nullable_json_column() {
    let Some(stand) =
        stand_or_skip("(id UInt32, fields_json Nullable(String)) ENGINE = MergeTree ORDER BY id")
            .await
    else {
        return;
    };
    stand
        .insert(
            "id, fields_json",
            &[
                r#"(1, '[{"name":"State","value":{"name":"Done"}}]')"#,
                r#"(2, '[{"name":"State","value":{"name":"Open"}}]')"#,
                r#"(3, '[{"name":"State","value":{"name":"Done"}}]')"#,
                "(4, NULL)",
            ],
        )
        .await;

    let metric = stand.metric(&json!({
        "fields": [
            {
                "column": "fields_json",
                "json": "value.name",
                "type": "string",
                "as_name": "state",
                "where": { "json": "name", "type": "string", "op": "eq", "value": "State" }
            },
            { "agg": "count", "type": "int", "as_name": "issues" }
        ],
        "group_by": ["state"],
        "order_by": ["state"]
    }));

    let result = stand.every_row(&metric).await;

    assert_eq!(
        pairs(&result),
        vec![
            (String::new(), "1".to_owned()),
            ("Done".to_owned(), "2".to_owned()),
            ("Open".to_owned(), "1".to_owned()),
        ]
    );

    stand.drop_table().await;
}

#[tokio::test]
async fn a_json_key_outside_the_identifier_charset_reads_its_value() {
    let Some(stand) =
        stand_or_skip("(id UInt32, raw_data String) ENGINE = MergeTree ORDER BY id").await
    else {
        return;
    };
    stand
        .insert(
            "id, raw_data",
            &[
                r#"(1, '{"environment":{"Region Name":"east"},"$type":"Launch"}')"#,
                r#"(2, '{"environment":{"Region Name":"west"},"$type":"Launch"}')"#,
                r#"(3, '{"environment":{"Region Name":"east"},"$type":"Launch"}')"#,
            ],
        )
        .await;

    let metric = stand.metric(&json!({
        "fields": [
            { "json": "environment.Region Name", "type": "string", "as_name": "stand" },
            { "agg": "count", "type": "int", "as_name": "launches" }
        ],
        "group_by": ["stand"],
        "order_by": ["stand"]
    }));

    let result = stand.every_row(&metric).await;

    assert_eq!(
        pairs(&result),
        vec![
            ("east".to_owned(), "2".to_owned()),
            ("west".to_owned(), "1".to_owned()),
        ]
    );

    stand.drop_table().await;
}

#[tokio::test]
async fn a_replacing_table_is_found_as_one_and_its_json_counted_once() {
    let Some(stand) = stand_or_skip(
        "(tool String, day DateTime, payload Nullable(String), version UInt32) \
         ENGINE = ReplacingMergeTree(version) ORDER BY (tool, day)",
    )
    .await
    else {
        return;
    };
    stand
        .insert(
            "tool, day, payload, version",
            &["('claude', '2026-09-01 10:00:00', '{\"session_count\": 3}', 1)"],
        )
        .await;
    stand
        .insert(
            "tool, day, payload, version",
            &["('claude', '2026-09-01 10:00:00', '{\"session_count\": 5}', 2)"],
        )
        .await;

    let engine = stand
        .runner
        .engine_of(None, &stand.table)
        .await
        .unwrap_or_else(|error| panic!("the engine reads: {error}"));
    let metric = stand.metric(&json!({
        "time": { "column": "day" },
        "fields": [
            { "column": "payload", "json": "session_count", "type": "int", "agg": "sum", "as_name": "sessions" }
        ]
    }));
    let (result, _) = stand
        .answer(&metric, &request("inf", Some(false)), engine)
        .await;

    assert_eq!(engine, TableEngine::ReplacingMergeTree);
    assert_eq!(totals(&result), vec!["5".to_owned()]);

    stand.drop_table().await;
}

#[tokio::test]
async fn a_table_the_warehouse_does_not_list_is_read_as_it_is() {
    let Some(stand) = stand_or_skip("(day DateTime) ENGINE = MergeTree ORDER BY day").await else {
        return;
    };

    let engine = stand
        .runner
        .engine_of(None, "no_such_table_here")
        .await
        .unwrap_or_else(|error| panic!("the engine reads: {error}"));

    assert_eq!(engine, TableEngine::Other);

    stand.drop_table().await;
}

#[tokio::test]
async fn a_date_column_buckets_at_every_grain() {
    let cases = [
        GrainCase {
            range: "2026-08-03/2026-08-04",
            grain: "hour",
            buckets: &[("2026-08-03 00:00:00", "2")],
            filled: 24,
        },
        GrainCase {
            range: "2026-08-01/2026-09-01",
            grain: "day",
            buckets: &[("2026-08-03 00:00:00", "2"), ("2026-08-04 00:00:00", "1")],
            filled: 31,
        },
        GrainCase {
            range: "2026-06-01/2026-09-01",
            grain: "week",
            buckets: &[("2026-08-03", "3")],
            filled: 14,
        },
        GrainCase {
            range: "2026-01-01/2026-09-01",
            grain: "month",
            buckets: &[("2026-08-01", "3")],
            filled: 8,
        },
    ];

    for column_type in ["Date", "Nullable(Date)", "DateTime64(3, 'UTC')"] {
        let Some(stand) = stand_or_skip(&format!(
            "(day {column_type}) ENGINE = MergeTree ORDER BY tuple()"
        ))
        .await
        else {
            return;
        };
        stand
            .insert(
                "day",
                &["('2026-08-03')", "('2026-08-03')", "('2026-08-04')"],
            )
            .await;
        let metric = stand.metric(&counted(&json!({ "time": { "column": "day" } })));

        for case in &cases {
            let (result, _) = stand
                .answer(&metric, &request(case.range, None), TableEngine::MergeTree)
                .await;
            let expected: Vec<(String, String)> = case
                .buckets
                .iter()
                .map(|(bucket, total)| ((*bucket).to_owned(), (*total).to_owned()))
                .collect();

            let held: Vec<(String, String)> = pairs(&result)
                .into_iter()
                .filter(|(_, total)| total != "0")
                .collect();

            assert_eq!(held, expected, "{column_type} at {}", case.grain);
            assert_eq!(
                result.rows.len(),
                case.filled,
                "{column_type} at {} answers every bucket of the window",
                case.grain
            );

            let now = Utc::now();
            let buckets: Vec<_> = result
                .rows
                .iter()
                .map(|row| row.first().and_then(Value::as_str).and_then(moment))
                .collect();
            let joined: Vec<usize> = request(case.range, None)
                .resolve(now)
                .ok()
                .and_then(|window| window.periods(now, &buckets))
                .unwrap_or_default()
                .iter()
                .filter_map(Period::row)
                .collect();
            assert_eq!(
                joined,
                (0..buckets.len()).collect::<Vec<_>>(),
                "{column_type} at {}: each bucket starts a period",
                case.grain
            );
        }

        stand.drop_table().await;
    }
}

#[derive(Debug)]
struct GrainCase {
    range: &'static str,
    grain: &'static str,
    buckets: &'static [(&'static str, &'static str)],
    filled: usize,
}

fn arrays(result: &RunResult) -> Vec<Value> {
    result.rows.iter().cloned().map(Value::Array).collect()
}

#[tokio::test]
async fn an_empty_day_reads_zero_for_a_count_or_a_sum_and_null_for_an_average() {
    let Some(stand) = stand_or_skip(
        "(occurred_at DateTime, minutes Int64) ENGINE = MergeTree ORDER BY occurred_at",
    )
    .await
    else {
        return;
    };
    stand
        .insert(
            "occurred_at, minutes",
            &[
                "('2026-09-01 04:00:00', 10)",
                "('2026-09-01 05:00:00', 20)",
                "('2026-09-03 09:00:00', 30)",
            ],
        )
        .await;

    let metric = stand.metric(&json!({
        "time": { "column": "occurred_at" },
        "fields": [
            { "agg": "count", "type": "int", "as_name": "runs" },
            { "column": "minutes", "type": "int", "agg": "sum", "as_name": "total_minutes" },
            { "column": "minutes", "type": "int", "agg": "avg", "as_name": "mean" }
        ]
    }));
    let (result, _) = stand
        .answer(
            &metric,
            &request("2026-09-01/2026-09-05", None),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(
        arrays(&result),
        vec![
            json!(["2026-09-01 00:00:00", 2, 30, 15]),
            json!(["2026-09-02 00:00:00", 0, 0, null]),
            json!(["2026-09-03 00:00:00", 1, 30, 30]),
            json!(["2026-09-04 00:00:00", 0, 0, null]),
        ]
    );

    stand.drop_table().await;
}

#[tokio::test]
async fn a_conditional_sum_of_a_nullable_column_reads_zero_when_no_row_of_a_bucket_meets_it() {
    let Some(stand) = stand_or_skip(
        "(occurred_at DateTime, kind String, minutes Nullable(Int64)) \
         ENGINE = MergeTree ORDER BY occurred_at",
    )
    .await
    else {
        return;
    };
    stand
        .insert(
            "occurred_at, kind, minutes",
            &[
                "('2026-09-01 04:00:00', 'a', 10)",
                "('2026-09-02 04:00:00', 'b', 20)",
            ],
        )
        .await;

    let metric = stand.metric(&json!({
        "time": { "column": "occurred_at" },
        "fields": [{
            "column": "minutes", "type": "int", "agg": "sum", "as_name": "a_minutes",
            "when": [{ "column": "kind", "type": "string", "op": "eq", "value": "a" }]
        }]
    }));
    let (result, _) = stand
        .answer(
            &metric,
            &request("2026-09-01/2026-09-03", None),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(
        arrays(&result),
        vec![
            json!(["2026-09-01 00:00:00", 10]),
            json!(["2026-09-02 00:00:00", 0]),
        ]
    );

    stand.drop_table().await;
}

#[tokio::test]
async fn a_last_value_reads_the_latest_row_and_a_sum_without_zero_fill_leaves_an_empty_day_empty() {
    let Some(stand) =
        stand_or_skip("(snapshot_at DateTime, used Int64) ENGINE = MergeTree ORDER BY snapshot_at")
            .await
    else {
        return;
    };
    stand
        .insert(
            "snapshot_at, used",
            &[
                "('2026-09-01 20:00:00', 15)",
                "('2026-09-01 08:00:00', 10)",
                "('2026-09-03 09:00:00', 30)",
            ],
        )
        .await;

    let metric = stand.metric(&json!({
        "time": { "column": "snapshot_at" },
        "fields": [
            { "column": "used", "type": "int", "agg": "last", "as_name": "latest" },
            { "column": "used", "type": "int", "agg": "sum", "as_name": "total", "zero_fill": false }
        ]
    }));
    let (result, _) = stand
        .answer(
            &metric,
            &request("2026-09-01/2026-09-04", None),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(
        arrays(&result),
        vec![
            json!(["2026-09-01 00:00:00", 15, 25]),
            json!(["2026-09-02 00:00:00", null, null]),
            json!(["2026-09-03 00:00:00", 30, 30]),
        ]
    );

    stand.drop_table().await;
}

#[tokio::test]
async fn a_last_value_is_null_when_the_latest_row_holds_null_or_no_row_meets_its_condition() {
    let Some(stand) = stand_or_skip(
        "(snapshot_at DateTime, used Nullable(Int64), org String) ENGINE = MergeTree ORDER BY snapshot_at",
    )
    .await
    else {
        return;
    };
    stand
        .insert(
            "snapshot_at, used, org",
            &[
                "('2026-09-01 08:00:00', 10, 'a')",
                "('2026-09-01 20:00:00', NULL, 'a')",
            ],
        )
        .await;

    let metric = stand.metric(&json!({
        "time": { "column": "snapshot_at" },
        "grain": "day",
        "fields": [
            { "column": "used", "type": "int", "agg": "last", "as_name": "latest" },
            { "column": "used", "type": "int", "agg": "last", "as_name": "latest_of_b",
              "when": [{ "column": "org", "type": "string", "op": "eq", "value": "b" }] }
        ]
    }));
    let (result, _) = stand
        .answer(
            &metric,
            &request("2026-09-01/2026-09-02", None),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(
        arrays(&result),
        vec![json!(["2026-09-01 00:00:00", null, null])],
        "the latest snapshot holds null, and no row is of org b"
    );

    stand.drop_table().await;
}

#[tokio::test]
async fn an_hourly_metric_over_a_year_answers_its_newest_hours_oldest_first() {
    let Some(stand) =
        stand_or_skip("(occurred_at DateTime) ENGINE = MergeTree ORDER BY occurred_at").await
    else {
        return;
    };
    execute(
        &stand.client,
        &format!(
            "INSERT INTO {} SELECT toDateTime('2025-12-31 23:00:00', 'UTC') - INTERVAL number HOUR \
             FROM numbers(1200)",
            stand.table
        ),
    )
    .await;

    let metric = stand.metric(&json!({
        "time": { "column": "occurred_at" },
        "grain": "hour",
        "fields": [{ "agg": "count", "type": "int", "as_name": "runs" }]
    }));
    let (result, _) = stand
        .answer(
            &metric,
            &request("2025-01-01/2026-01-01", None),
            TableEngine::MergeTree,
        )
        .await;

    let buckets = pairs(&result);
    assert_eq!(buckets.len(), 1000, "the default limit");
    assert_eq!(
        buckets.first().map(|(bucket, _)| bucket.as_str()),
        Some("2025-11-20 08:00:00")
    );
    assert_eq!(
        buckets.last().map(|(bucket, _)| bucket.as_str()),
        Some("2025-12-31 23:00:00"),
        "the last hour of the range stays under the limit"
    );
    assert!(result.reached_limit);

    stand.drop_table().await;
}

#[tokio::test]
async fn a_metric_that_fills_to_its_data_answers_no_bucket_after_its_last_row() {
    let Some(stand) = stand_or_skip(
        "(occurred_at DateTime, repo String) ENGINE = MergeTree ORDER BY occurred_at",
    )
    .await
    else {
        return;
    };
    stand
        .insert(
            "occurred_at, repo",
            &[
                "('2026-09-01 10:00:00', 'a')",
                "('2026-09-02 10:00:00', 'b')",
            ],
        )
        .await;

    let body = json!({
        "time": { "column": "occurred_at" },
        "fields": [
            { "column": "repo", "type": "string", "as_name": "repo" },
            { "agg": "count", "type": "int", "as_name": "runs" }
        ],
        "group_by": ["repo"]
    });
    let mut to_data = body.clone();
    to_data["fill_to"] = json!("data");
    let range = request("2026-09-01/2026-09-04", None);

    let (filled_to_data, _) = stand
        .answer(&stand.metric(&to_data), &range, TableEngine::MergeTree)
        .await;
    let (filled_to_window, _) = stand
        .answer(&stand.metric(&body), &range, TableEngine::MergeTree)
        .await;

    let through_data = vec![
        json!(["2026-09-01 00:00:00", "a", 1]),
        json!(["2026-09-01 00:00:00", "b", 0]),
        json!(["2026-09-02 00:00:00", "a", 0]),
        json!(["2026-09-02 00:00:00", "b", 1]),
    ];
    assert_eq!(
        arrays(&filled_to_data),
        through_data,
        "the days after the last row are unread, not zero"
    );
    let mut through_window = through_data;
    through_window.extend([
        json!(["2026-09-03 00:00:00", "a", 0]),
        json!(["2026-09-03 00:00:00", "b", 0]),
    ]);
    assert_eq!(
        arrays(&filled_to_window),
        through_window,
        "by default a day with no row reads 0 to the end of the range"
    );

    stand.drop_table().await;
}

#[tokio::test]
async fn a_filter_on_the_clock_column_narrows_the_rows_inside_the_window() {
    let Some(stand) =
        stand_or_skip("(occurred_at DateTime) ENGINE = MergeTree ORDER BY occurred_at").await
    else {
        return;
    };
    stand
        .insert(
            "occurred_at",
            &[
                "('2026-09-01 10:00:00')",
                "('2026-09-02 10:00:00')",
                "('2026-09-03 10:00:00')",
            ],
        )
        .await;

    let metric = stand.metric(&counted(&json!({
        "time": { "column": "occurred_at" },
        "filters": [{ "column": "occurred_at", "type": "string", "op": "gte", "value": "2026-09-02" }]
    })));
    let (result, _) = stand
        .answer(
            &metric,
            &request("2026-09-01/2026-09-04", Some(false)),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(totals(&result), vec!["2".to_owned()]);

    stand.drop_table().await;
}

#[tokio::test]
async fn an_in_filter_keeps_the_rows_whose_value_is_listed() {
    let Some(stand) = stand_or_skip(
        "(occurred_at DateTime, author String) ENGINE = MergeTree ORDER BY occurred_at",
    )
    .await
    else {
        return;
    };
    stand
        .insert(
            "occurred_at, author",
            &[
                "('2026-09-01 10:00:00', 'ann')",
                "('2026-09-01 11:00:00', 'bot-a')",
                "('2026-09-01 12:00:00', 'bot-b')",
            ],
        )
        .await;

    let metric = stand.metric(&counted(&json!({
        "time": { "column": "occurred_at" },
        "filters": [{ "column": "author", "type": "string", "op": "in", "value": ["bot-a", "bot-b"] }]
    })));
    let (result, _) = stand
        .answer(
            &metric,
            &request("2026-09-01/2026-09-02", Some(false)),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(totals(&result), vec!["2".to_owned()]);

    stand.drop_table().await;
}

#[tokio::test]
async fn an_in_filter_reads_an_enum_an_unsigned_and_a_decimal_column() {
    let Some(stand) = stand_or_skip(
        "(occurred_at DateTime, kind Enum8('push' = 1, 'pull' = 2), size UInt64, \
         ratio Decimal(10, 2), team LowCardinality(String)) ENGINE = MergeTree ORDER BY occurred_at",
    )
    .await
    else {
        return;
    };
    stand
        .insert(
            "occurred_at, kind, size, ratio, team",
            &[
                "('2026-09-01 10:00:00', 'push', 2, 1.5, 'core')",
                "('2026-09-01 11:00:00', 'pull', 3, 2.25, 'web')",
            ],
        )
        .await;

    for (filter, kept) in [
        (
            json!({ "column": "kind", "type": "string", "op": "in", "value": ["push"] }),
            "1",
        ),
        (
            json!({ "column": "size", "type": "int", "op": "in", "value": [-1, 2, 3] }),
            "2",
        ),
        (
            json!({ "column": "ratio", "type": "float", "op": "in", "value": [1.5] }),
            "1",
        ),
        (
            json!({ "column": "team", "type": "string", "op": "in", "value": ["web"] }),
            "1",
        ),
    ] {
        let metric = stand.metric(&counted(&json!({
            "time": { "column": "occurred_at" },
            "filters": [filter]
        })));

        let (result, _) = stand
            .answer(
                &metric,
                &request("2026-09-01/2026-09-02", Some(false)),
                TableEngine::MergeTree,
            )
            .await;

        assert_eq!(totals(&result), vec![kept.to_owned()], "{filter}");
    }

    stand.drop_table().await;
}

#[tokio::test]
async fn an_in_filter_of_one_value_keeps_the_rows_that_eq_keeps() {
    let Some(stand) = stand_or_skip(
        "(occurred_at DateTime, measured Float64, size UInt64) ENGINE = MergeTree ORDER BY occurred_at",
    )
    .await
    else {
        return;
    };
    stand
        .insert(
            "occurred_at, measured, size",
            &[
                "('2026-09-01 10:00:00', 1.9, 18446744073709551615)",
                "('2026-09-01 11:00:00', 1.0, 2)",
            ],
        )
        .await;

    for (column, value, kept) in [("measured", 1, "1"), ("size", -1, "0"), ("size", 2, "1")] {
        for (op, listed) in [("eq", json!(value)), ("in", json!([value]))] {
            let metric = stand.metric(&counted(&json!({
                "time": { "column": "occurred_at" },
                "filters": [{ "column": column, "type": "int", "op": op, "value": listed }]
            })));

            let (result, _) = stand
                .answer(
                    &metric,
                    &request("2026-09-01/2026-09-02", Some(false)),
                    TableEngine::MergeTree,
                )
                .await;

            assert_eq!(
                totals(&result),
                vec![kept.to_owned()],
                "{column} {op} {listed}"
            );
        }
    }

    stand.drop_table().await;
}

#[tokio::test]
async fn each_series_answers_every_bucket_and_an_empty_window_answers_nothing() {
    let Some(stand) = stand_or_skip(
        "(occurred_at DateTime, repo String) ENGINE = MergeTree ORDER BY occurred_at",
    )
    .await
    else {
        return;
    };
    stand
        .insert(
            "occurred_at, repo",
            &[
                "('2026-09-01 10:00:00', 'a')",
                "('2026-09-03 10:00:00', 'b')",
            ],
        )
        .await;

    let metric = stand.metric(&json!({
        "time": { "column": "occurred_at" },
        "fields": [
            { "column": "repo", "type": "string", "as_name": "repo" },
            { "agg": "count", "type": "int", "as_name": "runs" }
        ],
        "group_by": ["repo"]
    }));
    let (filled, _) = stand
        .answer(
            &metric,
            &request("2026-09-01/2026-09-04", None),
            TableEngine::MergeTree,
        )
        .await;
    let (empty, _) = stand
        .answer(
            &metric,
            &request("2026-10-01/2026-10-04", None),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(
        arrays(&filled),
        vec![
            json!(["2026-09-01 00:00:00", "a", 1]),
            json!(["2026-09-01 00:00:00", "b", 0]),
            json!(["2026-09-02 00:00:00", "a", 0]),
            json!(["2026-09-02 00:00:00", "b", 0]),
            json!(["2026-09-03 00:00:00", "a", 0]),
            json!(["2026-09-03 00:00:00", "b", 1]),
        ]
    );
    assert!(empty.rows.is_empty(), "{:?}", empty.rows);

    stand.drop_table().await;
}

#[tokio::test]
async fn a_distinct_count_counts_a_person_once_however_many_days_they_were_active() {
    let Some(stand) =
        stand_or_skip("(day Date, person String) ENGINE = MergeTree ORDER BY day").await
    else {
        return;
    };
    stand
        .insert(
            "day, person",
            &[
                "('2026-08-03', 'ann')",
                "('2026-08-04', 'ann')",
                "('2026-08-05', 'bob')",
                "('2026-08-10', 'ann')",
                "('2026-08-17', 'ann')",
                "('2026-08-18', 'bob')",
                "('2026-08-19', 'cid')",
                "('2026-08-24', 'bob')",
                "('2026-08-25', 'bob')",
                "('2026-08-31', 'ann')",
            ],
        )
        .await;

    let metric = stand.metric(&json!({
        "time": { "column": "day" },
        "fields": [
            { "column": "person", "type": "string", "agg": "count_distinct", "as_name": "active" }
        ]
    }));
    let (result, _) = stand
        .answer(
            &metric,
            &request("2026-08-03/2026-09-07", None),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(
        pairs(&result),
        vec![
            ("2026-08-03".to_owned(), "2".to_owned()),
            ("2026-08-10".to_owned(), "1".to_owned()),
            ("2026-08-17".to_owned(), "3".to_owned()),
            ("2026-08-24".to_owned(), "1".to_owned()),
            ("2026-08-31".to_owned(), "1".to_owned()),
        ]
    );

    stand.drop_table().await;
}

#[tokio::test]
async fn a_percentile_interpolates_between_the_nearest_values_and_reads_null_with_no_row() {
    let Some(stand) = stand_or_skip(
        "(occurred_at DateTime, hours Int64, state String) ENGINE = MergeTree ORDER BY occurred_at",
    )
    .await
    else {
        return;
    };
    let rows: Vec<String> = (1..=10)
        .map(|hours| format!("('2026-09-01 10:00:00', {hours}, 'merged')"))
        .collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    stand.insert("occurred_at, hours, state", &rows).await;

    let metric = stand.metric(&json!({
        "time": { "column": "occurred_at" },
        "fields": [
            { "column": "hours", "type": "int", "agg": "percentile", "p": 0.5,
              "as_name": "median", "unit": "h" },
            { "column": "hours", "type": "int", "agg": "percentile", "p": 0.75,
              "as_name": "p75", "unit": "h" },
            { "column": "hours", "type": "int", "agg": "percentile", "p": 0.85,
              "as_name": "closed_p85",
              "when": [{ "column": "state", "type": "string", "op": "eq", "value": "closed" }] }
        ]
    }));
    let (result, _) = stand
        .answer(
            &metric,
            &request("inf", Some(false)),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(
        result.rows,
        vec![vec![json!(5.5), json!(7.75), Value::Null]],
        "the median of 1 to 10 is 5.5, and p75 lies three quarters of the way from 7 to 8"
    );
    assert_eq!(
        result.units.get("p75"),
        Some(&crate::v3::domain::query::metric_query::Unit::Hours)
    );

    stand.drop_table().await;
}

#[tokio::test]
async fn a_distinct_count_reads_zero_and_a_percentile_null_in_a_bucket_with_no_row() {
    let Some(stand) = stand_or_skip(
        "(occurred_at DateTime, person String, hours Int64) ENGINE = MergeTree ORDER BY occurred_at",
    )
    .await
    else {
        return;
    };
    stand
        .insert(
            "occurred_at, person, hours",
            &[
                "('2026-09-01 10:00:00', 'ann', 2)",
                "('2026-09-01 11:00:00', 'bob', 4)",
                "('2026-09-01 12:00:00', 'ann', 6)",
                "('2026-09-03 09:00:00', 'cid', 8)",
            ],
        )
        .await;

    let metric = stand.metric(&json!({
        "time": { "column": "occurred_at" },
        "fields": [
            { "column": "person", "type": "string", "agg": "count_distinct", "as_name": "people" },
            { "column": "hours", "type": "int", "agg": "percentile", "p": 0.5, "as_name": "median" }
        ]
    }));
    let (result, _) = stand
        .answer(
            &metric,
            &request("2026-09-01/2026-09-04", None),
            TableEngine::MergeTree,
        )
        .await;

    assert_eq!(
        arrays(&result),
        vec![
            json!(["2026-09-01 00:00:00", 2, 4]),
            json!(["2026-09-02 00:00:00", 0, null]),
            json!(["2026-09-03 00:00:00", 1, 8]),
        ]
    );

    stand.drop_table().await;
}

#[tokio::test]
async fn a_rolling_range_over_a_date_clock_starts_at_the_first_day_it_holds_whole() {
    let Some(stand) = stand_or_skip("(day Date) ENGINE = MergeTree ORDER BY day").await else {
        return;
    };
    let today = Utc::now().date_naive();
    let day = |back: u64| {
        today
            .checked_sub_days(chrono::Days::new(back))
            .unwrap_or_else(|| panic!("{back} days before today is a date"))
    };
    let rows: Vec<String> = [7, 7, 6, 0]
        .into_iter()
        .map(|back| format!("('{}')", day(back)))
        .collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    stand.insert("day", &rows).await;

    let metric = stand.metric(&counted(&json!({ "time": { "column": "day" } })));
    let (result, _) = stand
        .answer(&metric, &request("P7D", None), TableEngine::MergeTree)
        .await;
    let answered = pairs(&result);

    assert_eq!(answered.len(), 7, "{answered:?}");
    assert_eq!(
        answered.first(),
        Some(&(format!("{} 00:00:00", day(6)), "1".to_owned())),
        "the day the range starts part way through is left out, not read as 0: {answered:?}"
    );
    assert_eq!(
        answered.last(),
        Some(&(format!("{today} 00:00:00"), "1".to_owned())),
        "{answered:?}"
    );

    stand.drop_table().await;
}

#[tokio::test]
async fn a_bucketed_rolling_range_totals_the_rows_its_unbucketed_range_totals() {
    let Some(stand) =
        stand_or_skip("(occurred_at DateTime) ENGINE = MergeTree ORDER BY occurred_at").await
    else {
        return;
    };
    let now = Utc::now();
    let start = now - chrono::TimeDelta::days(7);
    let rows: Vec<String> = [
        start - chrono::TimeDelta::hours(1),
        start + chrono::TimeDelta::minutes(1),
        now - chrono::TimeDelta::days(3),
        now - chrono::TimeDelta::hours(1),
    ]
    .into_iter()
    .map(stamp)
    .collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    stand.insert("occurred_at", &rows).await;

    let metric = stand.metric(&counted(&json!({ "time": { "column": "occurred_at" } })));
    let (bucketed, _) = stand
        .answer(&metric, &request("P7D", None), TableEngine::MergeTree)
        .await;
    let (total, _) = stand
        .answer(
            &metric,
            &request("P7D", Some(false)),
            TableEngine::MergeTree,
        )
        .await;
    let answered = pairs(&bucketed);
    let summed: u64 = answered
        .iter()
        .map(|(_, count)| {
            count
                .parse::<u64>()
                .unwrap_or_else(|error| panic!("`{count}` is a count: {error}"))
        })
        .sum();

    assert_eq!(totals(&total), vec!["3".to_owned()]);
    assert_eq!(summed, 3, "{answered:?}");
    assert_eq!(
        answered.first(),
        Some(&(format!("{} 00:00:00", start.date_naive()), "1".to_owned())),
        "the day the range starts part way through answers the rows the range holds: {answered:?}"
    );

    stand.drop_table().await;
}

#[tokio::test]
async fn a_pinned_coarse_grain_on_a_rolling_range_answers_its_buckets() {
    let Some(stand) =
        stand_or_skip("(occurred_at DateTime) ENGINE = MergeTree ORDER BY occurred_at").await
    else {
        return;
    };
    let now = Utc::now();
    let rows: Vec<String> = [
        now - chrono::TimeDelta::days(6),
        now - chrono::TimeDelta::minutes(1),
    ]
    .into_iter()
    .map(stamp)
    .collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    stand.insert("occurred_at", &rows).await;

    for (pinned, grain, range) in [
        ("week", Grain::Week, "P7D"),
        ("month", Grain::Month, "P30D"),
    ] {
        let metric = stand.metric(&counted(&json!({
            "time": { "column": "occurred_at" }, "grain": pinned
        })));

        let (result, _) = stand
            .answer(&metric, &request(range, None), TableEngine::MergeTree)
            .await;

        let answered = pairs(&result);
        let summed: u64 = answered
            .iter()
            .map(|(_, count)| count.parse::<u64>().unwrap_or_default())
            .sum();
        let starts: Vec<_> = answered.iter().map(|(bucket, _)| moment(bucket)).collect();
        assert_eq!(summed, 2, "{range} by {pinned}: {answered:?}");
        assert!(
            starts
                .iter()
                .all(|start| start.is_some_and(|start| grain.starts(start))),
            "{range} by {pinned} answers whole {pinned} buckets: {answered:?}"
        );
        assert!(
            starts
                .last()
                .copied()
                .flatten()
                .and_then(|last| grain.end(last))
                .is_some_and(|end| end > now),
            "{range} by {pinned} answers the {pinned} of now: {answered:?}"
        );
    }

    stand.drop_table().await;
}

#[tokio::test]
async fn an_ordered_and_limited_run_answers_the_whole_series_that_rank_first_and_says_so() {
    let Some(stand) = stand_or_skip(
        "(occurred_at DateTime, repo String) ENGINE = MergeTree ORDER BY occurred_at",
    )
    .await
    else {
        return;
    };
    stand
        .insert(
            "occurred_at, repo",
            &[
                "('2026-09-01 10:00:00', 'a')",
                "('2026-09-02 10:00:00', 'b')",
                "('2026-09-03 10:00:00', 'c')",
                "('2026-09-03 11:00:00', 'c')",
            ],
        )
        .await;

    let metric = stand.metric(&json!({
        "time": { "column": "occurred_at" },
        "fields": [
            { "column": "repo", "type": "string", "as_name": "repo" },
            { "agg": "count", "type": "int", "as_name": "runs" }
        ],
        "group_by": ["repo"],
        "order_by": { "field": "runs", "direction": "desc" },
        "limit": 6
    }));
    let (result, _) = stand
        .answer(
            &metric,
            &request("2026-09-01/2026-09-04", None),
            TableEngine::MergeTree,
        )
        .await;
    let mut answered = arrays(&result);
    let leading: Vec<Value> = answered.iter().take(2).map(|row| row[2].clone()).collect();
    answered.sort_by_key(ToString::to_string);

    assert_eq!(leading, vec![json!(2), json!(1)], "{answered:?}");
    assert_eq!(
        answered,
        vec![
            json!(["2026-09-01 00:00:00", "a", 1]),
            json!(["2026-09-01 00:00:00", "c", 0]),
            json!(["2026-09-02 00:00:00", "a", 0]),
            json!(["2026-09-02 00:00:00", "c", 0]),
            json!(["2026-09-03 00:00:00", "a", 0]),
            json!(["2026-09-03 00:00:00", "c", 2]),
        ],
        "3 buckets in a limit of 6 rows keep the 2 series with the most runs; a tie goes to the \
         name that sorts first"
    );
    assert!(result.reached_limit, "the run dropped the series b");

    stand.drop_table().await;
}

#[tokio::test]
async fn a_person_key_fills_every_bucket_and_a_distinct_count_counts_people_not_names() {
    let Some(stand) = stand_or_skip(
        "(occurred_at DateTime, reviewer_email String) ENGINE = MergeTree ORDER BY occurred_at",
    )
    .await
    else {
        return;
    };
    let people = format!("people_{}", Uuid::now_v7().simple());
    execute(&stand.client, &format!("CREATE DATABASE {people}")).await;
    execute(
        &stand.client,
        &format!(
            "CREATE TABLE {people}.identity_persons \
             (person_id UUID, value_type String, value_effective String, created_at DateTime) \
             ENGINE = MergeTree ORDER BY person_id"
        ),
    )
    .await;
    own_by_test_tenant(&stand.client, &format!("{people}.identity_persons")).await;
    execute(
        &stand.client,
        &format!(
            "INSERT INTO {people}.identity_persons VALUES \
             ('00000000-0000-0000-0000-000000000001', 'email', 'sam.one@example.com', '2026-01-01 00:00:00'), \
             ('00000000-0000-0000-0000-000000000001', 'display_name', 'Sam Example', '2026-01-01 00:00:00'), \
             ('00000000-0000-0000-0000-000000000002', 'email', 'sam.two@example.com', '2026-01-01 00:00:00'), \
             ('00000000-0000-0000-0000-000000000002', 'display_name', 'Sam Example', '2026-01-01 00:00:00')"
        ),
    )
    .await;
    stand
        .insert(
            "occurred_at, reviewer_email",
            &[
                "('2026-09-01 10:00:00', 'sam.one@example.com')",
                "('2026-09-01 11:00:00', 'sam.two@example.com')",
                "('2026-09-03 09:00:00', 'sam.one@example.com')",
                "('2026-09-03 10:00:00', 'nobody@example.com')",
            ],
        )
        .await;

    let runner = MetricRunner::for_tests(
        insight_clickhouse::Client::new(stand.client.config().clone()),
        People::new(people.clone()),
    );
    let metric = stand.metric(&json!({
        "time": { "column": "occurred_at" },
        "fields": [
            { "column": "reviewer_email", "type": "string", "person": "email", "as_name": "reviewer" },
            { "column": "reviewer_email", "type": "string", "person": "email",
              "agg": "count_distinct", "as_name": "people" }
        ],
        "group_by": ["reviewer"]
    }));
    let window = request("2026-09-01/2026-09-04", None)
        .resolve(Utc::now())
        .unwrap_or_else(|error| panic!("the window resolves: {error}"));
    let compiled = metric
        .compile_window(runner.scope(), &window, TableEngine::MergeTree, None)
        .unwrap_or_else(|error| panic!("the metric compiles: {error}"));
    let result = runner
        .run(&compiled)
        .await
        .unwrap_or_else(|error| panic!("the metric runs: {error}"));

    assert_eq!(
        arrays(&result),
        vec![
            json!(["2026-09-01 00:00:00", "Sam Example", 2]),
            json!(["2026-09-01 00:00:00", "nobody@example.com", 0]),
            json!(["2026-09-02 00:00:00", "Sam Example", 0]),
            json!(["2026-09-02 00:00:00", "nobody@example.com", 0]),
            json!(["2026-09-03 00:00:00", "Sam Example", 1]),
            json!(["2026-09-03 00:00:00", "nobody@example.com", 1]),
        ],
        "two people who share one name count as two"
    );

    stand.drop_table().await;
    execute(&stand.client, &format!("DROP DATABASE {people}")).await;
}
