use std::collections::BTreeMap;

use serde_json::{Value, json};
use uuid::Uuid;

use super::order::OrderKey;
use super::paged::wrap;
use super::{Point, Sort, columns_of};
use crate::v3::domain::kinds::widget::Role;
use crate::v3::domain::query::metric_query::{MetricQuery, MetricRunner, People, TableEngine};
use crate::v3::domain::query::time_window::Window;
use crate::v3::window_live_tests::{execute, live_client, own_by_test_tenant};

const SCHEMA: &str = "(label String, amount Decimal(38, 9), ratio Float64, quantity Int64, \
                      share Float32, code String) ENGINE = MergeTree ORDER BY label";
const ROWS: &str = "('three', 3, 3, 3, 0.5, '3'), ('half', 2.5, 2.5, 2, 0.25, '2'), \
                    ('one', 1, 1, 1, 0.1, '1')";

fn metric(table: &str) -> MetricQuery {
    serde_json::from_value(json!({
        "table": table,
        "fields": [
            { "column": "label", "type": "string", "as_name": "label" },
            { "column": "amount", "type": "int", "as_name": "whole_amount" },
            { "column": "amount", "type": "float", "as_name": "amount" },
            { "column": "ratio", "type": "int", "as_name": "whole_ratio" },
            { "column": "ratio", "type": "float", "as_name": "ratio" },
            { "column": "quantity", "type": "int", "as_name": "quantity" },
            { "column": "share", "type": "float", "as_name": "share" },
            { "column": "code", "type": "int", "as_name": "code" },
            { "column": "quantity", "type": "string", "as_name": "quantity_text" },
            { "column": "ratio", "type": "string", "as_name": "ratio_text" }
        ],
        "group_by": [],
        "filters": []
    }))
    .unwrap_or_else(|error| panic!("the fixture metric parses: {error}"))
}

async fn labels(
    runner: &MetricRunner,
    metric: &MetricQuery,
    column: &str,
    value: &Value,
) -> Vec<String> {
    let window = Window::legacy();
    let compiled = metric
        .compile_paged(runner.scope(), &window, TableEngine::Other, None, &[])
        .unwrap_or_else(|error| panic!("the metric compiles: {error}"));
    let columns = columns_of(
        &metric.column_kinds(None, false),
        &metric.labels(),
        &compiled,
    );
    let point = Point::resolve(
        BTreeMap::from([(Role::Y, value.clone())]),
        &[(Role::Y, column.to_owned())],
    )
    .unwrap_or_else(|error| panic!("the point resolves: {error}"));
    let narrowing = point
        .narrowing(&columns, &compiled, &window)
        .unwrap_or_else(|error| panic!("the point narrows `{column}`: {error}"));
    let sort = Sort {
        key: "label".to_owned(),
        descending: false,
    };
    let order = OrderKey::build(&columns, &sort, compiled.identity());

    let (sql, binds) = wrap(
        &compiled,
        &order,
        &narrowing.equalities,
        None,
        None,
        10,
        &columns,
    );
    let rows = runner
        .page(&sql, &binds)
        .await
        .unwrap_or_else(|error| panic!("`{sql}` runs: {error}"));

    rows.iter()
        .filter_map(|row| row.get("label").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn a_point_matches_the_number_the_read_shows_whatever_type_stores_it() {
    let Some(client) = live_client() else {
        return;
    };
    let table = format!("point_{}", Uuid::now_v7().simple());
    execute(&client, &format!("CREATE TABLE {table} {SCHEMA}")).await;
    own_by_test_tenant(&client, &table).await;
    execute(&client, &format!("INSERT INTO {table} VALUES {ROWS}")).await;
    let runner = MetricRunner::for_tests(
        insight_clickhouse::Client::new(client.config().clone()),
        People::new("identity"),
    );
    let metric = metric(&table);

    let cases = [
        ("whole_amount", json!(3), "three"),
        ("whole_ratio", json!(3), "three"),
        ("quantity", json!(3), "three"),
        ("amount", json!(2.5), "half"),
        ("ratio", json!(2.5), "half"),
        ("amount", json!(1), "one"),
        ("share", json!(0.1), "one"),
        ("code", json!(3), "three"),
        ("whole_amount", json!(2.5), "half"),
        ("whole_ratio", json!(2.5), "half"),
        ("quantity_text", json!(2), "half"),
        ("ratio_text", json!(2.5), "half"),
    ];
    let mut misses = Vec::new();
    for (column, value, expected) in cases {
        let matched = labels(&runner, &metric, column, &value).await;
        if matched != [expected] {
            misses.push(format!(
                "{column} = {value} matched {matched:?}, not [{expected:?}]"
            ));
        }
    }

    execute(&client, &format!("DROP TABLE IF EXISTS {table}")).await;
    assert!(misses.is_empty(), "{misses:#?}");
}
