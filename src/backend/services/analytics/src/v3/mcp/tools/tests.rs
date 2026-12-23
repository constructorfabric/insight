use std::error::Error;
use std::sync::Arc;

use axum::http::request::Parts;
use clickhouse::test::{Mock, handlers};
use insight_audit::{Action, Envelope, Record};
use rmcp::handler::server::tool::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::*;
use crate::v3::api::AppState;
use crate::v3::chat::ChatClient;
use crate::v3::domain::access::{PersonId, TenantId};
use crate::v3::domain::kinds::dashboard::{HeadingItem, TextItem, WidgetItem, WidgetSize};
use crate::v3::domain::personal::{Direction, MetricFormat, PersonalSettings};
use crate::v3::domain::query::metric_query::{People, Warehouse};
use crate::v3::store::catalog::{Catalog, Column, Layer, TableSchema};
use crate::v3::store::definitions::memory::MemoryDefinitions;
use crate::v3::store::identity::IdentityClient;

type R = Result<(), Box<dyn Error>>;

fn surfaces() -> CustomSurfaces {
    surfaces_over("http://offline.invalid")
}

fn surfaces_over(url: &str) -> CustomSurfaces {
    built_over(
        Catalog::fixed(Vec::new()),
        crate::v3::api::Datasets::holding(url, &[("commits", commits())]),
    )
}

fn commits() -> Value {
    json!({
        "title": "Commits",
        "fields": [
            { "name": "actor", "path": "actor", "type": "string" },
            { "name": "lines_added", "path": "lines_added", "type": "int" },
            { "name": "occurred_at", "path": "occurred_at", "type": "datetime" }
        ]
    })
}

fn surfaces_without_a_dataset() -> CustomSurfaces {
    built_over(
        Catalog::fixed(Vec::new()),
        crate::v3::api::Datasets::offline("http://offline.invalid"),
    )
}

fn surfaces_over_a_warehouse() -> CustomSurfaces {
    built_over(
        Catalog::fixed(vec![
            table(
                "bronze_github",
                "issues",
                Layer::Bronze,
                &[("number", "Int64"), ("title", "String")],
            ),
            table("silver", "fct_commit", Layer::Silver, &[("sha", "String")]),
        ]),
        crate::v3::api::Datasets::offline("http://offline.invalid"),
    )
}

fn table(database: &str, table: &str, layer: Layer, columns: &[(&str, &str)]) -> TableSchema {
    TableSchema {
        database: database.to_owned(),
        table: table.to_owned(),
        layer,
        engine: "ReplacingMergeTree".to_owned(),
        columns: columns
            .iter()
            .map(|(name, kind)| Column {
                name: (*name).to_owned(),
                kind: (*kind).to_owned(),
            })
            .collect(),
    }
}

fn built_over(catalog: Catalog, datasets: crate::v3::api::Datasets) -> CustomSurfaces {
    built_reading(catalog, datasets, "http://clickhouse.invalid")
}

fn built_reading(
    catalog: Catalog,
    datasets: crate::v3::api::Datasets,
    warehouse: &str,
) -> CustomSurfaces {
    built_with(catalog, datasets, warehouse, None)
}

fn built_with(
    catalog: Catalog,
    datasets: crate::v3::api::Datasets,
    warehouse: &str,
    identity: Option<IdentityClient>,
) -> CustomSurfaces {
    let state = state_with(catalog, datasets, warehouse, identity);

    CustomSurfaces::new(Arc::new(state))
}

fn state_with(
    catalog: Catalog,
    datasets: crate::v3::api::Datasets,
    warehouse: &str,
    identity: Option<IdentityClient>,
) -> AppState {
    let client =
        || insight_clickhouse::Client::new(insight_clickhouse::Config::new(warehouse, "insight"));

    let identity = identity.unwrap_or_else(|| {
        let Ok(identity) = IdentityClient::new("http://identity.invalid") else {
            panic!("a plain http base URL builds an identity client");
        };
        identity
    });

    AppState::new(
        Warehouse::for_tests(client(), People::new("identity")),
        Arc::new(MemoryDefinitions::new()),
        ChatClient::keyless(),
        identity,
        datasets,
        catalog,
    )
}

fn metric_body() -> Value {
    json!({
        "dataset": "commits",
        "fields": [
            {"field": "actor", "type": "string", "as_name": "actor"},
            {"field": "actor", "type": "string", "agg": "count", "as_name": "total"}
        ],
        "group_by": ["actor"]
    })
}

fn put(name: &str, body: Value) -> Parameters<WriteRequest> {
    Parameters(WriteRequest {
        id: None,
        name: name.to_owned(),
        body,
    })
}

fn replacing(id: &str, name: &str, body: Value) -> Parameters<WriteRequest> {
    Parameters(WriteRequest {
        id: Some(id.to_owned()),
        name: name.to_owned(),
        body,
    })
}

fn declaring(name: &str, body: Value) -> Parameters<PutRequest> {
    Parameters(PutRequest {
        name: name.to_owned(),
        body,
    })
}

fn created(result: &CallToolResult) -> String {
    let written = assert_accepted(result);

    written["id"]
        .as_str()
        .unwrap_or_else(|| panic!("a write answers its id: {written}"))
        .to_owned()
}

fn names(listed: &Value) -> Vec<String> {
    listed["items"]
        .as_array()
        .unwrap_or_else(|| panic!("a listing answers items: {listed}"))
        .iter()
        .map(|item| item["name"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[derive(Debug, Serialize, clickhouse::Row)]
struct NoTable {
    sorting_key: String,
}

fn parts(caller: Option<&str>) -> Extension<Parts> {
    parts_of(caller, insight_mcp::SubjectType::User, TenantId::TEST)
}

fn parts_without_data_write(caller: Option<&str>) -> Extension<Parts> {
    parts_of(caller, insight_mcp::SubjectType::ApiToken, TenantId::TEST)
}

fn parts_of(
    caller: Option<&str>,
    subject_type: insight_mcp::SubjectType,
    tenant: TenantId,
) -> Extension<Parts> {
    let Ok(request) = axum::http::Request::builder().body(()) else {
        panic!("an empty request builds");
    };
    let (mut parts, ()) = request.into_parts();
    if let Some(caller) = caller {
        let Some(grant) = insight_mcp::Grant::new(
            caller.to_owned(),
            subject_type,
            tenant.uuid(),
            "mcp:author",
            "admin",
        ) else {
            panic!("a real tenant makes a grant");
        };
        parts.extensions.insert(grant);
    }

    Extension(parts)
}

const ADMIN: &str = "0192a1b2-0000-7000-8000-000000000001";

fn administrator() -> Extension<Parts> {
    parts(Some(ADMIN))
}

fn reviews() -> Value {
    json!({
        "title": "Reviews",
        "fields": [
            { "name": "day", "path": "day", "type": "datetime", "default_clock": true },
            { "name": "reviewer", "path": "reviewer", "type": "string" }
        ]
    })
}

fn listing(kind: DefinitionKind) -> Parameters<KindRequest> {
    Parameters(KindRequest {
        kind,
        limit: None,
        offset: None,
        folder: None,
        tags: None,
        owned: None,
    })
}

fn finding(kind: DefinitionKind, query: &str) -> Parameters<SearchRequest> {
    Parameters(SearchRequest {
        kind,
        query: query.to_owned(),
        limit: None,
        offset: None,
    })
}

fn named(kind: DefinitionKind, id: &str) -> Parameters<IdRequest> {
    Parameters(IdRequest {
        kind,
        id: id.to_owned(),
    })
}

fn error_text(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|block| block.as_text().map(|text| text.text.clone()))
        .collect::<Vec<_>>()
        .join(" ")
}

fn assert_refused(result: &CallToolResult, expected: &str) {
    assert_eq!(result.is_error, Some(true), "should be refused: {result:?}");
    let text = error_text(result);
    assert!(
        text.contains(expected),
        "should mention {expected:?}: {text}"
    );
}

fn assert_accepted(result: &CallToolResult) -> Value {
    assert_ne!(
        result.is_error,
        Some(true),
        "should be accepted: {result:?}"
    );
    let Some(value) = result.structured_content.clone() else {
        panic!("an accepted call carries structured content: {result:?}");
    };

    value
}

#[test]
fn the_server_announces_exactly_the_eighteen_custom_surface_tools() {
    let tools = CustomSurfaces::tool_router().list_all();

    let mut names: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    names.sort_unstable();

    assert_eq!(
        names,
        [
            "add_to_folder",
            "arrange_dashboard",
            "create_folder",
            "delete_definition",
            "describe_tables",
            "get_definition",
            "list_datasets",
            "list_definitions",
            "list_folders",
            "list_tables",
            "list_tags",
            "put_dashboard",
            "put_dataset",
            "put_metric",
            "put_widget",
            "remove_from_folder",
            "run_metric",
            "search_definitions",
            "set_dashboard_tags",
        ]
    );
}

#[test]
fn every_tool_describes_itself_so_a_client_knows_when_to_reach_for_it() {
    for tool in CustomSurfaces::tool_router().list_all() {
        let Some(description) = tool.description.as_ref() else {
            panic!("tool {} has no description", tool.name);
        };
        assert!(
            description.len() > 30,
            "tool {} is described too thinly: {description}",
            tool.name
        );
    }
}

#[test]
fn put_widget_tells_a_client_how_to_stack_a_bar_and_turn_off_its_labels() {
    let tools = CustomSurfaces::tool_router().list_all();
    let Some(put_widget) = tools.iter().find(|tool| tool.name == "put_widget") else {
        panic!("put_widget is a tool");
    };
    let description = put_widget.description.as_deref().unwrap_or_default();

    assert!(description.contains("\"series\""), "{description}");
    assert!(description.contains("\"labels\": false"), "{description}");
    assert!(description.contains("\"colors\""), "{description}");
    assert!(description.contains("\"#2F80ED\""), "{description}");
}

#[test]
fn put_widget_tells_a_client_the_options_of_a_chart_and_a_stat() {
    let tools = CustomSurfaces::tool_router().list_all();
    let Some(put_widget) = tools.iter().find(|tool| tool.name == "put_widget") else {
        panic!("put_widget is a tool");
    };
    let description = put_widget.description.as_deref().unwrap_or_default();

    for option in [
        "`horizontal: true`",
        "`stack: \"percent\"`",
        "\"row_numbers\": false",
        "\"target\": {\"value\": 60",
        "\"compare\": {\"better\": \"lower\"}",
    ] {
        assert!(description.contains(option), "{option}: {description}");
    }
}

#[test]
fn put_widget_tells_a_client_how_to_list_the_records_behind_a_mark() {
    let tools = CustomSurfaces::tool_router().list_all();
    let Some(put_widget) = tools.iter().find(|tool| tool.name == "put_widget") else {
        panic!("put_widget is a tool");
    };
    let description = put_widget.description.as_deref().unwrap_or_default();

    assert!(
        description.contains("\"detail\": [\"<metric id>\", \"<metric id>\"]"),
        "{description}"
    );
    for told in [
        "up to 4 plain metrics",
        "the same columns in the same order, of the same kind and with the same `percent`, `exact`, `unit` and currency",
    ] {
        assert!(
            description.contains(told),
            "should tell {told:?}: {description}"
        );
    }
}

#[test]
fn put_widget_tells_a_client_every_kind_of_widget() {
    let tools = CustomSurfaces::tool_router().list_all();
    let Some(put_widget) = tools.iter().find(|tool| tool.name == "put_widget") else {
        panic!("put_widget is a tool");
    };
    let description = put_widget.description.as_deref().unwrap_or_default();

    for kind in ["heatmap", "funnel", "treemap", "scatter"] {
        assert!(
            description.contains(&format!("{{\"type\": \"{kind}\"")),
            "{kind}: {description}"
        );
    }
}

#[test]
fn put_widget_tells_a_client_how_to_describe_a_widget() {
    let tools = CustomSurfaces::tool_router().list_all();
    let Some(put_widget) = tools.iter().find(|tool| tool.name == "put_widget") else {
        panic!("put_widget is a tool");
    };
    let description = put_widget.description.as_deref().unwrap_or_default();

    assert!(
        description.contains("\"description\": \"Merge commits excluded\""),
        "{description}"
    );
    assert!(description.contains("1 to 160 characters"), "{description}");
}

#[test]
fn put_widget_tells_a_client_how_to_draw_several_columns_and_the_period_before() {
    let tools = CustomSurfaces::tool_router().list_all();
    let Some(put_widget) = tools.iter().find(|tool| tool.name == "put_widget") else {
        panic!("put_widget is a tool");
    };
    let description = put_widget.description.as_deref().unwrap_or_default();

    for option in [
        "\"y\": [\"commits\", \"reviews\"]",
        "\"compare\": true",
        "cannot have a `series` column",
    ] {
        assert!(description.contains(option), "{option}: {description}");
    }
}

#[test]
fn make_metric_personal_tells_a_client_how_to_name_the_record_columns() {
    let tools = CustomSurfaces::personal_tool_router().list_all();
    let Some(tool) = tools
        .iter()
        .find(|tool| tool.name == "make_metric_personal")
    else {
        panic!("make_metric_personal is a tool");
    };
    let description = tool.description.as_deref().unwrap_or_default();

    assert!(description.contains("`record_columns`"), "{description}");
    assert!(
        description.contains(
            "{\"key\": \"title\", \"column\": \"summary\", \"type\": \"string\", \"label\": \"Title\"}"
        ),
        "{description}"
    );
    assert!(description.contains("\"Ref\""), "{description}");
    assert!(description.contains("\"Date\""), "{description}");
    assert!(
        description.contains("not `time`, not `ref`"),
        "{description}"
    );
    assert!(
        description.contains("An empty list [] shows only the reference and the date."),
        "{description}"
    );

    let schema = Value::Object((*tool.input_schema).clone());
    let record = &schema["$defs"]["RecordColumn"];
    assert_eq!(
        schema["$defs"]["PersonalSettings"]["properties"]["record_columns"]["items"]["$ref"],
        json!("#/$defs/RecordColumn"),
        "{schema}"
    );
    assert_eq!(
        record["required"],
        json!(["key", "type", "label"]),
        "{schema}"
    );
    assert_eq!(
        record["properties"]["label"]["type"],
        json!("string"),
        "{schema}"
    );
    for source in ["column", "field"] {
        assert_eq!(
            record["properties"][source]["type"],
            json!(["string", "null"]),
            "{schema}"
        );
    }
    assert_eq!(record["additionalProperties"], json!(false), "{schema}");
}

#[test]
fn put_metric_tells_a_client_how_to_read_a_duration() {
    let tools = CustomSurfaces::tool_router().list_all();
    let Some(put_metric) = tools.iter().find(|tool| tool.name == "put_metric") else {
        panic!("put_metric is a tool");
    };
    let description = put_metric.description.as_deref().unwrap_or_default();

    assert!(description.contains("\"unit\": \"s\""), "{description}");
    assert!(description.contains("ms, s, min, h or d"), "{description}");
}

#[test]
fn put_metric_tells_a_client_how_to_label_a_column() {
    let tools = CustomSurfaces::tool_router().list_all();
    let Some(put_metric) = tools.iter().find(|tool| tool.name == "put_metric") else {
        panic!("put_metric is a tool");
    };
    let description = put_metric.description.as_deref().unwrap_or_default();

    assert!(
        description.contains("\"label\": \"Code sessions\""),
        "{description}"
    );
    assert!(description.contains("1 to 64 characters"), "{description}");
}

#[test]
fn put_metric_tells_a_client_how_to_declare_money_and_cents() {
    let tools = CustomSurfaces::tool_router().list_all();
    let Some(put_metric) = tools.iter().find(|tool| tool.name == "put_metric") else {
        panic!("put_metric is a tool");
    };
    let description = put_metric.description.as_deref().unwrap_or_default();

    assert!(
        description.contains("\"money\": {\"currency\": \"USD\"}"),
        "{description}"
    );
    assert!(description.contains("`\"cents\": true`"), "{description}");
    assert!(
        description.contains("1250 cents read as 12.5 in a run, on a board and in an alert"),
        "{description}"
    );
}

#[test]
fn put_widget_tells_a_client_that_a_target_on_money_is_in_whole_units() {
    let tools = CustomSurfaces::tool_router().list_all();
    let Some(put_widget) = tools.iter().find(|tool| tool.name == "put_widget") else {
        panic!("put_widget is a tool");
    };
    let description = put_widget.description.as_deref().unwrap_or_default();

    assert!(
        description.contains("on money, 15 is 15 whole units of its currency"),
        "{description}"
    );
}

#[test]
fn put_metric_tells_a_client_how_to_combine_metrics() {
    let tools = CustomSurfaces::tool_router().list_all();
    let Some(put_metric) = tools.iter().find(|tool| tool.name == "put_metric") else {
        panic!("put_metric is a tool");
    };
    let description = put_metric.description.as_deref().unwrap_or_default();

    assert!(description.contains("\"combine\""), "{description}");
    assert!(
        description.contains("\"field\": \"incidents.count\""),
        "{description}"
    );
    assert!(
        description.contains("\"add\": [\"a_members\", \"b_members\"]"),
        "{description}"
    );
    assert!(description.contains("\"when\": [{"), "{description}");
}

#[test]
fn put_metric_tells_a_client_how_to_fold_the_groups_after_the_top() {
    let tools = CustomSurfaces::tool_router().list_all();
    let Some(put_metric) = tools.iter().find(|tool| tool.name == "put_metric") else {
        panic!("put_metric is a tool");
    };
    let description = put_metric.description.as_deref().unwrap_or_default();

    assert!(
        description.contains("{\"top\": {\"by\": \"sessions\", \"n\": 10, \"other\": true}}"),
        "{description}"
    );
    assert!(
        description.contains("an avg, a count_distinct or a percentile is refused"),
        "{description}"
    );
}

#[test]
fn the_instructions_point_a_client_at_the_discovery_tool_first() {
    let instructions = insight_mcp::ToolSet::instructions(&surfaces());

    assert!(instructions.contains("list_datasets"), "{instructions}");
}

#[tokio::test]
async fn a_stored_metric_is_listed_and_read_back() -> R {
    let surfaces = surfaces();

    let id = created(
        &surfaces
            .put_metric(administrator(), put("Per actor", metric_body()))
            .await,
    );

    let listed = assert_accepted(
        &surfaces
            .list_definitions(administrator(), listing(DefinitionKind::Metric))
            .await,
    );
    assert_eq!(listed["items"], json!([{ "id": id, "name": "Per actor" }]));

    let read = assert_accepted(
        &surfaces
            .get_definition(administrator(), named(DefinitionKind::Metric, &id))
            .await,
    );
    assert_eq!(
        read,
        json!({ "id": id, "name": "Per actor", "body": metric_body() })
    );

    Ok(())
}

#[tokio::test]
async fn a_put_without_an_id_creates_and_one_with_an_id_replaces() -> R {
    let surfaces = surfaces();
    let first = created(
        &surfaces
            .put_metric(administrator(), put("Per actor", metric_body()))
            .await,
    );
    let second = created(
        &surfaces
            .put_metric(administrator(), put("Per actor", metric_body()))
            .await,
    );
    let narrower = json!({
        "dataset": "commits",
        "fields": [{"field": "actor", "type": "string", "as_name": "actor"}]
    });

    let replaced = assert_accepted(
        &surfaces
            .put_metric(
                administrator(),
                replacing(&first, "Actors", narrower.clone()),
            )
            .await,
    );

    assert_ne!(
        first, second,
        "a second create of one name is a second metric"
    );
    assert_eq!(
        replaced,
        json!({ "id": first, "name": "Actors", "created": false })
    );
    let read = assert_accepted(
        &surfaces
            .get_definition(administrator(), named(DefinitionKind::Metric, &first))
            .await,
    );
    assert_eq!(read["body"], narrower);
    let listed = assert_accepted(
        &surfaces
            .list_definitions(administrator(), listing(DefinitionKind::Metric))
            .await,
    );
    assert_eq!(listed["total"], json!(2));

    Ok(())
}

#[tokio::test]
async fn a_put_replacing_an_id_nobody_holds_is_refused_and_stores_nothing() {
    let surfaces = surfaces();

    let refused = surfaces
        .put_metric(
            administrator(),
            replacing("nowhere", "Per actor", metric_body()),
        )
        .await;

    assert_refused(&refused, "metric `nowhere` was not found");
    let listed = assert_accepted(
        &surfaces
            .list_definitions(administrator(), listing(DefinitionKind::Metric))
            .await,
    );
    assert_eq!(listed["total"], json!(0));
}

#[tokio::test]
async fn a_put_whose_name_is_blank_is_refused() {
    let refused = surfaces()
        .put_metric(administrator(), put("   ", metric_body()))
        .await;

    assert_refused(&refused, "a name is 1 to 128 characters");
}

#[tokio::test]
async fn reading_a_definition_that_was_never_stored_says_so() {
    let result = surfaces()
        .get_definition(administrator(), named(DefinitionKind::Dashboard, "absent"))
        .await;

    assert_refused(&result, "was not found");
}

#[tokio::test]
async fn an_id_that_cannot_be_one_names_nothing() {
    let result = surfaces()
        .get_definition(
            administrator(),
            named(DefinitionKind::Metric, "not a valid id"),
        )
        .await;

    assert_refused(&result, "metric `not a valid id` was not found");
}

#[tokio::test]
async fn a_widget_drawing_a_column_its_metric_does_not_produce_is_refused() -> R {
    let surfaces = surfaces();
    let metric = created(
        &surfaces
            .put_metric(administrator(), put("Per actor", metric_body()))
            .await,
    );

    let result = surfaces
        .put_widget(
            administrator(),
            put(
                "Chart",
                json!({"type": "line", "metric": metric, "x": "actor", "y": "lines"}),
            ),
        )
        .await;

    assert_refused(&result, "lines");

    Ok(())
}

#[tokio::test]
async fn a_widget_naming_a_metric_that_is_not_stored_is_refused() {
    let result = surfaces()
        .put_widget(
            administrator(),
            put(
                "Chart",
                json!({"type": "table", "metric": "absent", "columns": []}),
            ),
        )
        .await;

    assert_refused(&result, "no metric named");
}

#[tokio::test]
async fn a_metric_a_widget_still_draws_is_not_deleted() -> R {
    let surfaces = surfaces();
    let metric = created(
        &surfaces
            .put_metric(administrator(), put("Per actor", metric_body()))
            .await,
    );
    created(
        &surfaces
            .put_widget(
                administrator(),
                put(
                    "Actor chart",
                    json!({"type": "line", "metric": metric, "x": "actor", "y": "total"}),
                ),
            )
            .await,
    );

    let result = surfaces
        .delete_definition(administrator(), named(DefinitionKind::Metric, &metric))
        .await;

    assert_refused(&result, "Actor chart");

    Ok(())
}

#[tokio::test]
async fn a_dashboard_is_stored_and_then_removed() -> R {
    let surfaces = surfaces();
    let board = created(
        &surfaces
            .put_dashboard(
                administrator(),
                put("Board", json!({"title": "Example board", "widgets": []})),
            )
            .await,
    );

    assert_accepted(
        &surfaces
            .delete_definition(administrator(), named(DefinitionKind::Dashboard, &board))
            .await,
    );

    let listed = assert_accepted(
        &surfaces
            .list_definitions(administrator(), listing(DefinitionKind::Dashboard))
            .await,
    );
    assert_eq!(listed["items"], json!([]));

    Ok(())
}

#[tokio::test]
async fn deleting_a_definition_that_was_never_stored_says_so() {
    let result = surfaces()
        .delete_definition(administrator(), named(DefinitionKind::Widget, "absent"))
        .await;

    assert_refused(&result, "was not found");
}

#[tokio::test]
async fn running_a_metric_that_was_never_stored_says_so() {
    let result = surfaces()
        .run_metric(
            administrator(),
            Parameters(RunRequest {
                id: "absent".to_owned(),
                range: None,
                bucket: None,
            }),
        )
        .await;

    assert_refused(&result, "was not found");
}

#[tokio::test]
async fn a_range_the_server_does_not_know_is_refused_by_the_tool() {
    let result = surfaces()
        .run_metric(
            administrator(),
            Parameters(RunRequest {
                id: "absent".to_owned(),
                range: Some("P14D".to_owned()),
                bucket: None,
            }),
        )
        .await;

    assert_refused(&result, "P14D");
}

async fn bucketing_upstream() -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|error| panic!("the upstream must bind: {error}"));
    let address = listener
        .local_addr()
        .unwrap_or_else(|error| panic!("the upstream must have an address: {error}"));
    let upstream = axum::Router::new().route(
        "/",
        axum::routing::post(|sql: String| async move {
            if sql.contains("countIf(isNull(") {
                return axum::Json(json!({
                    "meta": [],
                    "data": [{"newest": "1757516400000", "undated": "0"}]
                }));
            }

            axum::Json(json!({
                "meta": [{"name": "bucket", "type": "DateTime"}, {"name": "total", "type": "UInt64"}],
                "data": [{"bucket": "2026-09-10 00:00:00", "total": "2"}]
            }))
        }),
    );
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, upstream).await;
    });

    (format!("http://{address}"), server)
}

#[tokio::test]
async fn a_bucketed_run_answers_its_rows_without_the_periods_the_portal_reads() {
    let (url, server) = bucketing_upstream().await;
    let surfaces = built_reading(
        Catalog::fixed(Vec::new()),
        crate::v3::api::Datasets::holding(&url, &[("commits", commits())]),
        &url,
    );
    let metric = created(
        &surfaces
            .put_metric(
                administrator(),
                put(
                    "Commits per day",
                    json!({
                        "dataset": "commits",
                        "time": {"field": "occurred_at"},
                        "fields": [{"agg": "count", "type": "int", "as_name": "total"}]
                    }),
                ),
            )
            .await,
    );

    let answer = assert_accepted(
        &surfaces
            .run_metric(
                administrator(),
                Parameters(RunRequest {
                    id: metric,
                    range: Some("2026-09-09/2026-09-12".to_owned()),
                    bucket: None,
                }),
            )
            .await,
    );

    assert_eq!(answer["rows"], json!([["2026-09-10 00:00:00", 2]]));
    assert_eq!(answer.get("periods"), None);
    assert_eq!(answer.get("period_rows"), None);
    server.abort();
}

#[tokio::test]
async fn a_metric_over_any_warehouse_table_is_stored() {
    let result = surfaces_without_a_dataset()
        .put_metric(
            administrator(),
            put(
                "sessions_per_tool",
                json!({
                    "table": "silver.class_ai_assistant_usage",
                    "time": {"column": "day"},
                    "fields": [
                        {"column": "tool", "type": "string", "as_name": "tool"},
                        {
                            "column": "surface_metrics_json",
                            "json": "session_count",
                            "type": "int",
                            "agg": "sum",
                            "as_name": "sessions"
                        }
                    ],
                    "group_by": ["tool"]
                }),
            ),
        )
        .await;

    assert_accepted(&result);
}

#[tokio::test]
async fn a_metric_naming_no_table_is_not_stored() {
    let result = surfaces()
        .put_metric(
            administrator(),
            put(
                "over_nothing",
                json!({
                    "fields": [{"agg": "count", "type": "int", "as_name": "total"}]
                }),
            ),
        )
        .await;

    assert_refused(&result, "must name the `dataset` or the `table` it reads");
}

#[tokio::test]
async fn a_metric_whose_maximum_range_is_not_a_duration_is_not_stored() {
    let result = surfaces()
        .put_metric(
            administrator(),
            put(
                "bad_cap",
                json!({
                    "dataset": "commits",
                    "time": {"field": "occurred_at"},
                    "max_range": "P0D",
                    "fields": [{"agg": "count", "type": "int", "as_name": "total"}]
                }),
            ),
        )
        .await;

    assert_refused(&result, "P0D");
}

#[tokio::test]
async fn a_metric_that_declares_a_clock_and_a_cap_is_stored() -> R {
    let surfaces = surfaces();

    assert_accepted(
        &surfaces
            .put_metric(
                administrator(),
                put(
                    "opened",
                    json!({
                        "dataset": "commits",
                        "time": {"field": "occurred_at"},
                        "max_range": "P1Y",
                        "fields": [{"agg": "count", "type": "int", "as_name": "total"}]
                    }),
                ),
            )
            .await,
    );

    Ok(())
}

#[tokio::test]
async fn with_nothing_declared_the_listing_says_who_declares_a_dataset() {
    let result = surfaces_without_a_dataset()
        .list_datasets(administrator())
        .await;

    assert_eq!(result.is_error, Some(false), "{result:?}");
    let said = format!("{result:?}");
    assert!(said.contains("administrator"), "{said}");
}

#[tokio::test]
async fn search_definitions_matches_a_name_and_a_body() {
    let surfaces = surfaces();
    assert_accepted(
        &surfaces
            .put_metric(
                administrator(),
                put(
                    "lines_per_day",
                    json!({
                        "dataset": "commits",
                        "fields": [{"field": "lines_added", "type": "int", "as_name": "lines"}]
                    }),
                ),
            )
            .await,
    );
    assert_accepted(
        &surfaces
            .put_metric(administrator(), put("actors", metric_body()))
            .await,
    );

    let by_body = assert_accepted(
        &surfaces
            .search_definitions(
                administrator(),
                finding(DefinitionKind::Metric, "lines_added"),
            )
            .await,
    );
    assert_eq!(names(&by_body), ["lines_per_day"]);

    let by_name = assert_accepted(
        &surfaces
            .search_definitions(administrator(), finding(DefinitionKind::Metric, "actors"))
            .await,
    );
    assert_eq!(names(&by_name), ["actors"]);
}

#[tokio::test]
async fn an_empty_search_returns_everything_of_that_kind() {
    let surfaces = surfaces();
    assert_accepted(
        &surfaces
            .put_metric(administrator(), put("actors", metric_body()))
            .await,
    );

    let all = assert_accepted(
        &surfaces
            .search_definitions(administrator(), finding(DefinitionKind::Metric, "   "))
            .await,
    );

    assert_eq!(names(&all), ["actors"]);
}

#[tokio::test]
async fn a_page_answers_its_own_slice_and_the_whole_count() {
    let surfaces = surfaces();
    for name in ["a_one", "b_two", "c_three"] {
        assert_accepted(
            &surfaces
                .put_metric(administrator(), put(name, metric_body()))
                .await,
        );
    }

    let first = assert_accepted(
        &surfaces
            .list_definitions(
                administrator(),
                Parameters(KindRequest {
                    kind: DefinitionKind::Metric,
                    limit: Some(2),
                    offset: None,
                    folder: None,
                    tags: None,
                    owned: None,
                }),
            )
            .await,
    );
    assert_eq!(names(&first), ["a_one", "b_two"]);
    assert_eq!(first["total"], json!(3));

    let second = assert_accepted(
        &surfaces
            .list_definitions(
                administrator(),
                Parameters(KindRequest {
                    kind: DefinitionKind::Metric,
                    limit: Some(2),
                    offset: Some(2),
                    folder: None,
                    tags: None,
                    owned: None,
                }),
            )
            .await,
    );
    assert_eq!(names(&second), ["c_three"]);
    assert_eq!(second["total"], json!(3));
}

#[tokio::test]
async fn a_search_pages_the_matches_and_counts_all_of_them() {
    let surfaces = surfaces();
    for name in ["git_one", "git_two", "wiki_one"] {
        assert_accepted(
            &surfaces
                .put_metric(administrator(), put(name, metric_body()))
                .await,
        );
    }

    let page = assert_accepted(
        &surfaces
            .search_definitions(
                administrator(),
                Parameters(SearchRequest {
                    kind: DefinitionKind::Metric,
                    query: "git_".to_owned(),
                    limit: Some(1),
                    offset: Some(1),
                }),
            )
            .await,
    );

    assert_eq!(names(&page), ["git_two"]);
    assert_eq!(page["total"], json!(2));
}

#[tokio::test]
async fn a_page_beyond_the_cap_is_refused_rather_than_served() {
    let surfaces = surfaces();

    assert_refused(
        &surfaces
            .list_definitions(
                administrator(),
                Parameters(KindRequest {
                    kind: DefinitionKind::Metric,
                    limit: Some(5_000),
                    offset: None,
                    folder: None,
                    tags: None,
                    owned: None,
                }),
            )
            .await,
        "limit must be between 1 and 200",
    );
}

#[tokio::test]
async fn arranging_a_board_orders_its_widgets_and_captions_them() {
    let surfaces = surfaces();
    let metric = created(
        &surfaces
            .put_metric(administrator(), put("Per actor", metric_body()))
            .await,
    );
    let mut widgets = Vec::new();
    for widget in ["First", "Second"] {
        widgets.push(created(
            &surfaces
                .put_widget(
                    administrator(),
                    put(
                        widget,
                        json!({"type": "table", "metric": metric, "columns": ["actor"]}),
                    ),
                )
                .await,
        ));
    }
    let board = created(
        &surfaces
            .put_dashboard(
                administrator(),
                put(
                    "Board",
                    json!({"title": "Example board", "widgets": widgets}),
                ),
            )
            .await,
    );

    let arranged = assert_accepted(
        &surfaces
            .arrange_dashboard(
                administrator(),
                Parameters(ArrangeRequest {
                    id: board.clone(),
                    items: vec![
                        Item::Heading(HeadingItem {
                            heading: "Per person".to_owned(),
                        }),
                        Item::Widget(WidgetItem {
                            widget: widgets[1].clone(),
                            size: None,
                        }),
                        Item::Text(TextItem {
                            text: "Bots excluded.".to_owned(),
                        }),
                        Item::Widget(WidgetItem {
                            widget: widgets[0].clone(),
                            size: Some(WidgetSize::Large),
                        }),
                    ],
                }),
            )
            .await,
    );

    assert_eq!(
        arranged,
        json!({
            "title": "Example board",
            "items": [
                { "heading": "Per person" },
                { "widget": widgets[1] },
                { "text": "Bots excluded." },
                { "widget": widgets[0], "size": "large" }
            ]
        })
    );
    let read = assert_accepted(
        &surfaces
            .get_definition(administrator(), named(DefinitionKind::Dashboard, &board))
            .await,
    );
    assert_eq!(read["name"], "Board", "laying a board out keeps its name");
}

#[tokio::test]
async fn arranging_a_board_keeps_the_ranges_a_reader_picks_from() {
    let surfaces = surfaces();
    let metric = created(
        &surfaces
            .put_metric(administrator(), put("Per actor", metric_body()))
            .await,
    );
    let widget = created(
        &surfaces
            .put_widget(
                administrator(),
                put(
                    "Actors",
                    json!({"type": "table", "metric": metric, "columns": ["actor"]}),
                ),
            )
            .await,
    );
    let board = created(
        &surfaces
            .put_dashboard(
                administrator(),
                put(
                    "Board",
                    json!({
                        "title": "Example board",
                        "items": [{ "widget": widget }],
                        "time_ranges": ["P7D", "PMC", "PQC"],
                        "default_range": "PMC"
                    }),
                ),
            )
            .await,
    );

    assert_accepted(
        &surfaces
            .arrange_dashboard(
                administrator(),
                Parameters(ArrangeRequest {
                    id: board.clone(),
                    items: vec![
                        Item::Heading(HeadingItem {
                            heading: "Per person".to_owned(),
                        }),
                        Item::Widget(WidgetItem {
                            widget: widget.clone(),
                            size: None,
                        }),
                    ],
                }),
            )
            .await,
    );

    let read = assert_accepted(
        &surfaces
            .get_definition(administrator(), named(DefinitionKind::Dashboard, &board))
            .await,
    );
    assert_eq!(
        read["body"],
        json!({
            "title": "Example board",
            "items": [{ "heading": "Per person" }, { "widget": widget }],
            "time_ranges": ["P7D", "PMC", "PQC"],
            "default_range": "PMC"
        })
    );
}

#[tokio::test]
async fn arranging_a_board_around_a_widget_that_is_not_there_is_refused() {
    let surfaces = surfaces();
    let board = created(
        &surfaces
            .put_dashboard(
                administrator(),
                put("Board", json!({"title": "Example board", "widgets": []})),
            )
            .await,
    );

    assert_refused(
        &surfaces
            .arrange_dashboard(
                administrator(),
                Parameters(ArrangeRequest {
                    id: board,
                    items: vec![Item::Widget(WidgetItem {
                        widget: "absent".to_owned(),
                        size: None,
                    })],
                }),
            )
            .await,
        "widget `absent` was not found",
    );
}

#[tokio::test]
async fn arranging_a_board_that_is_not_there_is_refused() {
    let surfaces = surfaces();

    assert_refused(
        &surfaces
            .arrange_dashboard(
                administrator(),
                Parameters(ArrangeRequest {
                    id: "absent".to_owned(),
                    items: Vec::new(),
                }),
            )
            .await,
        "dashboard `absent` was not found",
    );
}

#[tokio::test]
async fn a_board_whose_widget_asks_for_a_size_that_is_not_a_class_is_refused() {
    let surfaces = surfaces();

    assert_refused(
        &surfaces
            .put_dashboard(
                administrator(),
                put(
                    "Board",
                    json!({"title": "Example board", "items": [{"widget": "w", "size": "huge"}]}),
                ),
            )
            .await,
        "items[0]",
    );
}

#[tokio::test]
async fn a_declared_dataset_is_listed_for_a_metric_to_read() {
    let mock = Mock::new();
    mock.add(handlers::provide(vec![String::from("Atomic")]));
    mock.add(handlers::provide(Vec::<NoTable>::new()));
    mock.add(handlers::record_ddl());
    let surfaces = surfaces_over(mock.url());

    let stored = assert_accepted(
        &surfaces
            .put_dataset(administrator(), declaring("reviews", reviews()))
            .await,
    );
    assert_eq!(stored["declaration"], reviews());

    let listed = assert_accepted(&surfaces.list_datasets(administrator()).await);
    let Some(datasets) = listed["datasets"].as_str() else {
        panic!("the listing describes the datasets: {listed}");
    };
    assert!(datasets.contains("reviews: Reviews"), "{datasets}");
}

#[tokio::test]
async fn a_declaration_wrong_in_several_places_names_every_one() {
    let surfaces = surfaces();

    let refused = surfaces
        .put_dataset(
            administrator(),
            declaring(
                "reviews",
                json!({
                    "title": "Reviews",
                    "fields": [
                        { "name": "day", "path": "day", "type": "datetime" },
                        { "name": "day", "path": "other", "type": "int" }
                    ],
                    "row_identity": ["nowhere"]
                }),
            ),
        )
        .await;

    assert_refused(&refused, "fields[1].name");
    assert_refused(&refused, "row_identity[0]");
}

#[tokio::test]
async fn a_replacement_that_would_break_a_metric_names_the_metric() {
    let surfaces = surfaces();
    let metric = created(
        &surfaces
            .put_metric(administrator(), put("Per actor", metric_body()))
            .await,
    );

    assert_refused(
        &surfaces
            .put_dataset(
                administrator(),
                declaring(
                    "commits",
                    json!({
                        "title": "Commits",
                        "fields": [
                            { "name": "occurred_at", "path": "occurred_at", "type": "datetime" }
                        ]
                    }),
                ),
            )
            .await,
        &metric,
    );
}

#[tokio::test]
async fn a_board_draws_a_metric_over_a_warehouse_table() -> R {
    let surfaces = surfaces_without_a_dataset();
    let metric = created(
        &surfaces
            .put_metric(
                administrator(),
                put(
                    "Sessions by day",
                    json!({
                        "table": "silver.class_ai_assistant_usage",
                        "time": {"column": "day"},
                        "fields": [{
                            "column": "surface_metrics_json",
                            "json": "session_count",
                            "type": "int",
                            "agg": "sum",
                            "as_name": "sessions"
                        }]
                    }),
                ),
            )
            .await,
    );

    let widget = created(
        &surfaces
            .put_widget(
                administrator(),
                put(
                    "Sessions line",
                    json!({"type": "line", "metric": metric, "x": "bucket", "y": "sessions"}),
                ),
            )
            .await,
    );
    assert_accepted(
        &surfaces
            .put_dashboard(
                administrator(),
                put(
                    "AI usage",
                    json!({
                        "title": "AI usage",
                        "items": [{"widget": widget}],
                        "time_ranges": ["P7D", "P30D"],
                        "default_range": "P30D"
                    }),
                ),
            )
            .await,
    );

    Ok(())
}

#[tokio::test]
async fn every_warehouse_table_is_listed_by_database_name_and_layer() {
    let result = surfaces_over_a_warehouse()
        .list_tables(Parameters(TablesRequest { database: None }))
        .await;

    let listed = assert_accepted(&result);
    assert_eq!(
        listed,
        json!({
            "total": 2,
            "tables": [
                {"database": "bronze_github", "table": "issues", "layer": "bronze"},
                {"database": "silver", "table": "fct_commit", "layer": "silver"}
            ]
        })
    );
}

#[tokio::test]
async fn a_declaration_no_verified_caller_stands_behind_is_refused() {
    let surfaces = surfaces();

    assert_refused(
        &surfaces
            .put_dataset(parts(None), declaring("reviews", reviews()))
            .await,
        "administrator",
    );
}

#[tokio::test]
async fn a_personal_token_without_the_data_write_scope_declares_no_dataset() {
    let surfaces = surfaces();

    assert_refused(
        &surfaces
            .put_dataset(
                parts_without_data_write(Some(ADMIN)),
                declaring("reviews", reviews()),
            )
            .await,
        "v3:data-write",
    );
}

#[tokio::test]
async fn a_table_listing_can_be_narrowed_to_one_database() {
    let result = surfaces_over_a_warehouse()
        .list_tables(Parameters(TablesRequest {
            database: Some("silver".to_owned()),
        }))
        .await;

    let listed = assert_accepted(&result);
    assert_eq!(listed["total"], json!(1));
    assert_eq!(listed["tables"][0]["table"], json!("fct_commit"));
}

#[tokio::test]
async fn a_described_table_carries_its_columns_and_engine_and_an_unknown_name_is_said_so() {
    let result = surfaces_over_a_warehouse()
        .describe_tables(Parameters(DescribeTablesRequest {
            tables: vec!["silver.fct_commit".to_owned(), "silver.nothing".to_owned()],
        }))
        .await;

    let described = assert_accepted(&result);
    assert_eq!(
        described,
        json!({
            "tables": [{
                "database": "silver",
                "table": "fct_commit",
                "layer": "silver",
                "engine": "ReplacingMergeTree",
                "columns": [{"name": "sha", "type": "String"}]
            }],
            "unknown": ["silver.nothing"]
        })
    );
}

#[tokio::test]
async fn a_description_of_nothing_or_of_too_much_is_refused() {
    let surfaces = surfaces_over_a_warehouse();

    let none = surfaces
        .describe_tables(Parameters(DescribeTablesRequest { tables: Vec::new() }))
        .await;
    let many = surfaces
        .describe_tables(Parameters(DescribeTablesRequest {
            tables: (0..=DESCRIBE_LIMIT).map(|n| format!("db.t{n}")).collect(),
        }))
        .await;

    assert_refused(&none, "at least one table");
    assert_refused(&many, "at most 20 tables");
}

fn listing_in(kind: DefinitionKind, folder: &str) -> Parameters<KindRequest> {
    Parameters(KindRequest {
        kind,
        limit: None,
        offset: None,
        folder: Some(folder.to_owned()),
        tags: None,
        owned: None,
    })
}

fn folder_named(name: &str) -> Parameters<FolderRequest> {
    Parameters(FolderRequest {
        name: name.to_owned(),
    })
}

fn entry(dashboard: &str, folder: &str) -> Parameters<EntryRequest> {
    Parameters(EntryRequest {
        dashboard: dashboard.to_owned(),
        folder: folder.to_owned(),
    })
}

fn person(raw: &str) -> PersonId {
    PersonId::parse(raw).unwrap_or_else(|| panic!("`{raw}` is a person id"))
}

async fn board(surfaces: &CustomSurfaces, id: &str) {
    board_of(surfaces, id, ADMIN).await;
}

async fn board_of(surfaces: &CustomSurfaces, id: &str, owner: &str) {
    let parsed = DefinitionId::parse(id).unwrap_or_else(|error| panic!("{id}: {error}"));

    surfaces
        .state
        .of(crate::v3::domain::access::TenantId::TEST)
        .definitions()
        .apply(&[
            crate::v3::domain::definition::Change::Create(
                DefinitionKind::Dashboard,
                parsed.clone(),
                DefinitionLabel::of_id(&parsed),
                json!({"title": id, "widgets": []}),
            ),
            crate::v3::domain::definition::Change::Own {
                dashboard: parsed,
                owner: person(owner),
            },
        ])
        .await
        .unwrap_or_else(|error| panic!("`{id}` must store: {error}"));
}

async fn rewrite(surfaces: &CustomSurfaces, id: &str) {
    assert_accepted(
        &surfaces
            .put_dashboard(
                administrator(),
                replacing(id, id, json!({"title": id, "widgets": []})),
            )
            .await,
    );
}

async fn made_folder(surfaces: &CustomSurfaces, name: &str) -> String {
    let made = assert_accepted(
        &surfaces
            .create_folder(administrator(), folder_named(name))
            .await,
    );

    made["id"]
        .as_str()
        .unwrap_or_else(|| panic!("a made folder names its id: {made}"))
        .to_owned()
}

async fn folders_of(surfaces: &CustomSurfaces, dashboard: &str) -> Value {
    let read = assert_accepted(
        &surfaces
            .get_definition(administrator(), named(DefinitionKind::Dashboard, dashboard))
            .await,
    );

    read["folders"].clone()
}

#[test]
fn the_instructions_name_the_folder_tools() {
    let instructions = insight_mcp::ToolSet::instructions(&surfaces());

    for tool in [
        "list_folders",
        "create_folder",
        "add_to_folder",
        "remove_from_folder",
    ] {
        assert!(instructions.contains(tool), "{tool}: {instructions}");
    }
}

#[tokio::test]
async fn a_made_folder_is_listed_with_what_it_holds() {
    let surfaces = surfaces();
    board(&surfaces, "delivery").await;

    let id = made_folder(&surfaces, "Platform").await;
    let listed = assert_accepted(&surfaces.list_folders(administrator()).await);

    assert_eq!(
        listed,
        json!({
            "folders": [{
                "id": id,
                "name": "Platform",
                "owner_person_id": ADMIN,
                "access": "owner",
                "dashboards": 0
            }],
            "unfiled": 1
        })
    );
}

#[tokio::test]
async fn a_folder_name_another_folder_holds_makes_a_second_folder() {
    let surfaces = surfaces();
    let first = made_folder(&surfaces, "Platform").await;

    let second = assert_accepted(
        &surfaces
            .create_folder(administrator(), folder_named("platform"))
            .await,
    );

    assert_ne!(second["id"], json!(first));
}

#[tokio::test]
async fn a_folder_name_of_nothing_is_refused() {
    let clash = surfaces()
        .create_folder(administrator(), folder_named("  "))
        .await;

    assert_refused(&clash, "1 to 64 characters");
}

#[tokio::test]
async fn a_dashboard_is_added_to_folders_and_taken_out_of_one() {
    let surfaces = surfaces();
    let platform = made_folder(&surfaces, "Platform").await;
    let product = made_folder(&surfaces, "Product").await;
    board(&surfaces, "delivery").await;

    let added = assert_accepted(
        &surfaces
            .add_to_folder(administrator(), entry("delivery", &platform))
            .await,
    );
    assert_accepted(
        &surfaces
            .add_to_folder(administrator(), entry("delivery", &product))
            .await,
    );
    let both = folders_of(&surfaces, "delivery").await;
    assert_accepted(
        &surfaces
            .remove_from_folder(administrator(), entry("delivery", &platform))
            .await,
    );

    assert_eq!(added["carries"], json!(true));
    assert_eq!(
        both,
        json!([
            { "id": platform, "name": "Platform" },
            { "id": product, "name": "Product" }
        ])
    );
    assert_eq!(
        folders_of(&surfaces, "delivery").await,
        json!([{ "id": product, "name": "Product" }])
    );
}

#[tokio::test]
async fn adding_to_a_folder_that_is_not_there_is_refused() {
    let surfaces = surfaces();
    board(&surfaces, "delivery").await;

    let added = surfaces
        .add_to_folder(
            administrator(),
            entry("delivery", "0192a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b"),
        )
        .await;

    assert_refused(&added, "no folder has the id");
}

#[tokio::test]
async fn adding_a_dashboard_that_is_not_there_is_refused() {
    let surfaces = surfaces();
    let id = made_folder(&surfaces, "Platform").await;

    let added = surfaces
        .add_to_folder(administrator(), entry("nowhere", &id))
        .await;

    assert_refused(&added, "no dashboard has the id `nowhere`");
}

#[tokio::test]
async fn rewriting_a_dashboard_keeps_its_folders_and_a_new_one_lands_in_none() {
    let surfaces = surfaces();
    let id = made_folder(&surfaces, "Platform").await;
    board(&surfaces, "delivery").await;
    assert_accepted(
        &surfaces
            .add_to_folder(administrator(), entry("delivery", &id))
            .await,
    );

    rewrite(&surfaces, "delivery").await;
    board(&surfaces, "hiring").await;

    assert_eq!(folders_of(&surfaces, "delivery").await[0]["id"], json!(id));
    assert_eq!(folders_of(&surfaces, "hiring").await, json!([]));
}

#[tokio::test]
async fn a_dashboard_listing_narrows_to_one_folder_or_to_the_unfiled() {
    let surfaces = surfaces();
    let id = made_folder(&surfaces, "Platform").await;
    board(&surfaces, "delivery").await;
    board(&surfaces, "hiring").await;
    assert_accepted(
        &surfaces
            .add_to_folder(administrator(), entry("delivery", &id))
            .await,
    );

    let filed = assert_accepted(
        &surfaces
            .list_definitions(administrator(), listing_in(DefinitionKind::Dashboard, &id))
            .await,
    );
    let unfiled = assert_accepted(
        &surfaces
            .list_definitions(
                administrator(),
                listing_in(DefinitionKind::Dashboard, "unfiled"),
            )
            .await,
    );

    assert_eq!(names(&filed), ["delivery"]);
    assert_eq!(names(&unfiled), ["hiring"]);
}

#[tokio::test]
async fn only_dashboards_are_listed_by_folder() {
    let listed = surfaces()
        .list_definitions(
            administrator(),
            listing_in(DefinitionKind::Metric, "unfiled"),
        )
        .await;

    assert_refused(&listed, "are not filed in folders");
}

#[tokio::test]
async fn a_listing_in_a_folder_that_is_not_an_id_is_refused() {
    let listed = surfaces()
        .list_definitions(
            administrator(),
            listing_in(DefinitionKind::Dashboard, "Platform"),
        )
        .await;

    assert_refused(&listed, "folder ids are UUIDs");
}

#[test]
fn an_entry_tool_names_both_its_dashboard_and_its_folder() {
    let tools = CustomSurfaces::tool_router().list_all();

    for name in ["add_to_folder", "remove_from_folder"] {
        let Some(tool) = tools.iter().find(|tool| tool.name == name) else {
            panic!("{name} is announced");
        };
        let schema = Value::Object((*tool.input_schema).clone());

        assert_eq!(
            schema["required"],
            json!(["dashboard", "folder"]),
            "{name}: {schema}"
        );
    }
    assert!(tools.iter().all(|tool| tool.name != "move_dashboard"));
}

fn tagging(id: &str, tags: &[&str]) -> Parameters<TagsRequest> {
    Parameters(TagsRequest {
        id: id.to_owned(),
        tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
    })
}

fn listing_tagged(
    kind: DefinitionKind,
    folder: Option<&str>,
    tags: &[&str],
) -> Parameters<KindRequest> {
    Parameters(KindRequest {
        kind,
        limit: None,
        offset: None,
        folder: folder.map(str::to_owned),
        tags: Some(tags.iter().map(|tag| (*tag).to_owned()).collect()),
        owned: None,
    })
}

async fn tags_of(surfaces: &CustomSurfaces, dashboard: &str) -> Value {
    let read = assert_accepted(
        &surfaces
            .get_definition(administrator(), named(DefinitionKind::Dashboard, dashboard))
            .await,
    );

    read["tags"].clone()
}

#[test]
fn the_instructions_name_the_tag_tools() {
    let instructions = insight_mcp::ToolSet::instructions(&surfaces());

    for tool in ["list_tags", "set_dashboard_tags"] {
        assert!(instructions.contains(tool), "{tool}: {instructions}");
    }
}

#[tokio::test]
async fn a_dashboard_s_tags_are_set_and_listed_with_their_counts() {
    let surfaces = surfaces();
    board(&surfaces, "delivery").await;
    board(&surfaces, "support").await;

    let set = assert_accepted(
        &surfaces
            .set_dashboard_tags(
                administrator(),
                tagging("delivery", &["Platform", "Delivery"]),
            )
            .await,
    );
    assert_accepted(
        &surfaces
            .set_dashboard_tags(administrator(), tagging("support", &["platform"]))
            .await,
    );
    let listed = assert_accepted(&surfaces.list_tags(administrator()).await);

    assert_eq!(
        set,
        json!({ "dashboard": "delivery", "tags": ["Delivery", "Platform"] })
    );
    assert_eq!(
        listed,
        json!({
            "tags": [
                { "name": "Delivery", "dashboards": 1 },
                { "name": "Platform", "dashboards": 2 }
            ]
        })
    );
}

#[tokio::test]
async fn a_set_answers_the_stored_spelling_of_a_tag_that_exists() {
    let surfaces = surfaces();
    board(&surfaces, "delivery").await;
    board(&surfaces, "support").await;
    assert_accepted(
        &surfaces
            .set_dashboard_tags(administrator(), tagging("delivery", &["Delivery"]))
            .await,
    );

    let set = assert_accepted(
        &surfaces
            .set_dashboard_tags(administrator(), tagging("support", &["DELIVERY"]))
            .await,
    );

    assert_eq!(set["tags"], json!(["Delivery"]));
}

#[tokio::test]
async fn a_dashboard_read_answers_its_body_folder_and_tags() {
    let surfaces = surfaces();
    board(&surfaces, "delivery").await;
    assert_accepted(
        &surfaces
            .set_dashboard_tags(administrator(), tagging("delivery", &["beta", "Alpha"]))
            .await,
    );

    let read = assert_accepted(
        &surfaces
            .get_definition(
                administrator(),
                named(DefinitionKind::Dashboard, "delivery"),
            )
            .await,
    );

    assert_eq!(
        read,
        json!({
            "id": "delivery",
            "name": "delivery",
            "body": { "title": "delivery", "widgets": [] },
            "owner_person_id": ADMIN,
            "access": "owner",
            "carries": true,
            "folders": [],
            "tags": ["Alpha", "beta"]
        })
    );
}

#[tokio::test]
async fn rewriting_a_tagged_dashboard_keeps_its_tags() {
    let surfaces = surfaces();
    board(&surfaces, "delivery").await;
    assert_accepted(
        &surfaces
            .set_dashboard_tags(administrator(), tagging("delivery", &["Delivery"]))
            .await,
    );

    rewrite(&surfaces, "delivery").await;

    assert_eq!(tags_of(&surfaces, "delivery").await, json!(["Delivery"]));
}

#[tokio::test]
async fn an_empty_set_clears_and_the_tag_goes() {
    let surfaces = surfaces();
    board(&surfaces, "delivery").await;
    assert_accepted(
        &surfaces
            .set_dashboard_tags(administrator(), tagging("delivery", &["Delivery"]))
            .await,
    );

    assert_accepted(
        &surfaces
            .set_dashboard_tags(administrator(), tagging("delivery", &[]))
            .await,
    );

    assert_eq!(tags_of(&surfaces, "delivery").await, json!([]));
    assert_eq!(
        assert_accepted(&surfaces.list_tags(administrator()).await),
        json!({ "tags": [] })
    );
}

#[tokio::test]
async fn a_set_the_rules_refuse_says_why() {
    let surfaces = surfaces();
    board(&surfaces, "delivery").await;
    let eleven: Vec<String> = (0..11).map(|index| format!("t{index}")).collect();
    let eleven: Vec<&str> = eleven.iter().map(String::as_str).collect();

    let blank = surfaces
        .set_dashboard_tags(administrator(), tagging("delivery", &["  "]))
        .await;
    let crowded = surfaces
        .set_dashboard_tags(administrator(), tagging("delivery", &eleven))
        .await;
    let nowhere = surfaces
        .set_dashboard_tags(administrator(), tagging("nowhere", &["Delivery"]))
        .await;

    assert_refused(&blank, "1 to 32 characters");
    assert_refused(&crowded, "at most 10 tags");
    assert_refused(&nowhere, "no dashboard has the id `nowhere`");
}

#[tokio::test]
async fn a_set_past_the_cap_is_refused_and_says_why() {
    let surfaces = surfaces();
    for index in 0..crate::v3::domain::tags::MAX_TAGS / 10 {
        let name = format!("b{index}");
        board(&surfaces, &name).await;
        let full: Vec<String> = (0..10).map(|tag| format!("t{index}_{tag}")).collect();
        let full: Vec<&str> = full.iter().map(String::as_str).collect();
        assert_accepted(
            &surfaces
                .set_dashboard_tags(administrator(), tagging(&name, &full))
                .await,
        );
    }
    board(&surfaces, "last").await;

    let refused = surfaces
        .set_dashboard_tags(administrator(), tagging("last", &["one more"]))
        .await;

    assert_refused(&refused, "200 tags");
}

#[tokio::test]
async fn a_dashboard_listing_narrows_to_any_of_the_tags_inside_a_folder() {
    let surfaces = surfaces();
    let id = made_folder(&surfaces, "Platform").await;
    for (name, tags) in [
        ("delivery", &["Alpha"][..]),
        ("delivery_ai", &["Alpha", "Beta"][..]),
        ("hiring", &["Beta"][..]),
        ("support", &["Gamma"][..]),
    ] {
        board(&surfaces, name).await;
        assert_accepted(
            &surfaces
                .set_dashboard_tags(administrator(), tagging(name, tags))
                .await,
        );
    }
    assert_accepted(
        &surfaces
            .add_to_folder(administrator(), entry("delivery", &id))
            .await,
    );

    let everywhere = assert_accepted(
        &surfaces
            .list_definitions(
                administrator(),
                listing_tagged(DefinitionKind::Dashboard, None, &["alpha", "BETA"]),
            )
            .await,
    );
    let filed = assert_accepted(
        &surfaces
            .list_definitions(
                administrator(),
                listing_tagged(DefinitionKind::Dashboard, Some(&id), &["alpha", "beta"]),
            )
            .await,
    );

    assert_eq!(names(&everywhere), ["delivery", "delivery_ai", "hiring"]);
    assert_eq!(everywhere["total"], 3);
    assert_eq!(names(&filed), ["delivery"]);
}

#[tokio::test]
async fn only_dashboards_are_listed_by_tag() {
    let listed = surfaces()
        .list_definitions(
            administrator(),
            listing_tagged(DefinitionKind::Metric, None, &["Alpha"]),
        )
        .await;

    assert_refused(&listed, "metrics are not tagged");
}

#[test]
fn a_set_names_its_dashboard_and_its_tags() {
    let tools = CustomSurfaces::tool_router().list_all();
    let Some(tool) = tools.iter().find(|tool| tool.name == "set_dashboard_tags") else {
        panic!("set_dashboard_tags is announced");
    };

    let schema = Value::Object((*tool.input_schema).clone());

    assert_eq!(schema["required"], json!(["id", "tags"]), "{schema}");
    assert!(schema["properties"]["tags"]["description"].is_string());
}

const SOMEONE_ELSE: &str = "0192a1b2-0000-7000-8000-000000000002";

fn someone_else() -> Extension<Parts> {
    parts(Some(SOMEONE_ELSE))
}

#[tokio::test]
async fn a_call_whose_subject_is_not_a_person_reaches_no_definition() {
    let surfaces = surfaces();

    for caller in [parts(None), parts(Some("test-admin"))] {
        let listed = surfaces
            .list_definitions(caller, listing(DefinitionKind::Dashboard))
            .await;

        assert_refused(&listed, "only an administrator");
    }
}

#[tokio::test]
async fn a_dashboard_put_without_an_id_is_the_subjects_own() {
    let surfaces = surfaces();

    let id = created(
        &surfaces
            .put_dashboard(
                administrator(),
                put("Board", json!({"title": "Board", "widgets": []})),
            )
            .await,
    );
    let read = assert_accepted(
        &surfaces
            .get_definition(administrator(), named(DefinitionKind::Dashboard, &id))
            .await,
    );

    assert_eq!(read["owner_person_id"], json!(ADMIN));
    assert_eq!(read["access"], json!("owner"));
}

#[tokio::test]
async fn a_dashboard_the_subject_cannot_see_is_neither_listed_read_nor_written() {
    let surfaces = surfaces();
    board_of(&surfaces, "private", SOMEONE_ELSE).await;
    board(&surfaces, "mine").await;

    let listed = assert_accepted(
        &surfaces
            .list_definitions(administrator(), listing(DefinitionKind::Dashboard))
            .await,
    );
    let read = surfaces
        .get_definition(administrator(), named(DefinitionKind::Dashboard, "private"))
        .await;
    let written = surfaces
        .put_dashboard(
            administrator(),
            replacing("private", "Taken", json!({"title": "Taken", "widgets": []})),
        )
        .await;
    let tagged = surfaces
        .set_dashboard_tags(administrator(), tagging("private", &["Alpha"]))
        .await;

    assert_eq!(names(&listed), ["mine"]);
    assert_eq!(listed["total"], 1);
    assert_eq!(listed["items"][0]["access"], json!("owner"));
    for refused in [&read, &written] {
        assert_refused(refused, "dashboard `private` was not found");
    }
    assert_refused(&tagged, "no dashboard has the id `private`");
    let theirs = assert_accepted(
        &surfaces
            .get_definition(someone_else(), named(DefinitionKind::Dashboard, "private"))
            .await,
    );
    assert_eq!(theirs["body"], json!({"title": "private", "widgets": []}));
}

#[tokio::test]
async fn a_viewer_reads_a_shared_dashboard_but_may_not_change_it() {
    let surfaces = surfaces();
    board_of(&surfaces, "theirs", SOMEONE_ELSE).await;
    let parsed = DefinitionId::parse("theirs").unwrap_or_else(|error| panic!("{error}"));
    crate::v3::domain::sharing::Grants::grant(
        surfaces
            .state
            .of(crate::v3::domain::access::TenantId::TEST)
            .store(),
        crate::v3::domain::sharing::Shared::Dashboard(&parsed),
        crate::v3::domain::access::Grantee::Person(person(ADMIN)),
        crate::v3::domain::access::Level::Viewer,
        person(SOMEONE_ELSE),
    )
    .await
    .unwrap_or_else(|error| panic!("{error}"));

    let read = assert_accepted(
        &surfaces
            .get_definition(administrator(), named(DefinitionKind::Dashboard, "theirs"))
            .await,
    );
    let written = surfaces
        .put_dashboard(
            administrator(),
            replacing(
                "theirs",
                "Mine now",
                json!({"title": "Mine", "widgets": []}),
            ),
        )
        .await;
    let removed = surfaces
        .delete_definition(administrator(), named(DefinitionKind::Dashboard, "theirs"))
        .await;

    assert_eq!(read["access"], json!("viewer"));
    assert_eq!(read["carries"], json!(false));
    assert_eq!(read["owner_person_id"], json!(SOMEONE_ELSE));
    assert_refused(
        &written,
        "only the owner or an editor can change this dashboard",
    );
    assert_refused(&removed, "only the owner can delete this dashboard");
}

const ALICE: &str = "0192a1b2-0000-7000-8000-0000000000c1";
const STRANGER: &str = "0192a1b2-0000-7000-8000-0000000000d1";

fn people_commits() -> Value {
    json!({
        "title": "Commits",
        "fields": [
            { "name": "occurred_at", "path": "occurred_at", "type": "datetime", "default_clock": true },
            { "name": "author", "path": "author", "type": "string", "person": "email" },
            { "name": "lines", "path": "lines", "type": "int" }
        ]
    })
}

fn lines_metric() -> Value {
    json!({
        "dataset": "commits",
        "fields": [
            { "field": "author", "type": "string", "as_name": "author" },
            { "field": "lines", "type": "int", "agg": "sum", "as_name": "lines" }
        ],
        "group_by": ["author"]
    })
}

fn lines_settings() -> PersonalSettings {
    PersonalSettings {
        person_field: "author".to_owned(),
        value_field: "lines".to_owned(),
        unit: Some("lines".to_owned()),
        format: MetricFormat::Number,
        direction: Direction::HigherIsBetter,
        description: "Lines merged in the period".to_owned(),
        record_columns: None,
    }
}

fn personal_request(metric: &str, settings: PersonalSettings) -> Parameters<PersonalRequest> {
    Parameters(PersonalRequest {
        metric: metric.to_owned(),
        settings,
    })
}

fn for_metric(metric: &str) -> Parameters<MetricRequest> {
    Parameters(MetricRequest {
        metric: metric.to_owned(),
    })
}

fn to_grantee(metric: &str, grantee: &str) -> Parameters<GranteeRequest> {
    Parameters(GranteeRequest {
        metric: metric.to_owned(),
        grantee: grantee.to_owned(),
    })
}

async fn warehouse(failing: bool) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|error| panic!("the upstream must bind: {error}"));
    let address = listener
        .local_addr()
        .unwrap_or_else(|error| panic!("the upstream must have an address: {error}"));
    let answering = axum::Router::new().route(
        "/",
        axum::routing::post(move |sql: String| async move {
            if failing {
                return (
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    axum::Json(json!({ "exception": "synthetic failure" })),
                );
            }
            if sql.contains("AS undated") {
                return (
                    axum::http::StatusCode::OK,
                    axum::Json(json!({
                        "meta": [{ "name": "undated", "type": "UInt64" }],
                        "data": [{ "undated": "0" }]
                    })),
                );
            }

            (
                axum::http::StatusCode::OK,
                axum::Json(json!({
                    "meta": [
                        { "name": "author", "type": "String" },
                        { "name": "lines", "type": "Nullable(Int64)" }
                    ],
                    "data": [
                        { "author": "alice@example.com", "lines": "15" },
                        { "author": "bob@example.com", "lines": "7" },
                        { "author": "carol@example.com", "lines": null }
                    ]
                })),
            )
        }),
    );
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, answering).await;
    });

    (format!("http://{address}"), server)
}

async fn personal_surfaces(failing: bool) -> (CustomSurfaces, tokio::task::JoinHandle<()>) {
    let (url, server) = warehouse(failing).await;
    let surfaces = built_reading(
        Catalog::fixed(Vec::new()),
        crate::v3::api::Datasets::holding(&url, &[("commits", people_commits())]),
        &url,
    );

    (surfaces, server)
}

async fn personal_of(surfaces: &CustomSurfaces, metric: &str) -> Option<PersonalSettings> {
    let id = DefinitionId::parse(metric).unwrap_or_else(|error| panic!("an id: {error}"));

    surfaces
        .view(TenantId::TEST)
        .store()
        .personal_of(&id)
        .await
        .unwrap_or_else(|error| panic!("the settings are read: {error}"))
}

#[tokio::test]
async fn make_personal_answers_people_with_values() -> R {
    let (surfaces, server) = personal_surfaces(false).await;
    let metric = created(
        &surfaces
            .put_metric(administrator(), put("Lines", lines_metric()))
            .await,
    );

    let answer = assert_accepted(
        &surfaces
            .make_metric_personal(administrator(), personal_request(&metric, lines_settings()))
            .await,
    );

    assert_eq!(answer["calculation"], "sum");
    assert_eq!(answer["people_with_values"], 2);
    assert_eq!(
        personal_of(&surfaces, &metric).await,
        Some(lines_settings())
    );
    server.abort();

    Ok(())
}

#[tokio::test]
async fn make_personal_refuses_a_metric_without_a_person_field() {
    let (surfaces, server) = personal_surfaces(false).await;
    let metric = created(
        &surfaces
            .put_metric(administrator(), put("Lines", lines_metric()))
            .await,
    );
    let settings = PersonalSettings {
        person_field: "nobody".to_owned(),
        ..lines_settings()
    };

    let result = surfaces
        .make_metric_personal(administrator(), personal_request(&metric, settings))
        .await;

    assert_refused(&result, "person field `nobody`");
    assert_eq!(personal_of(&surfaces, &metric).await, None);
    server.abort();
}

#[tokio::test]
async fn make_personal_refuses_a_metric_with_no_time_source() {
    let (url, server) = warehouse(false).await;
    let surfaces = built_reading(
        Catalog::fixed(Vec::new()),
        crate::v3::api::Datasets::holding(
            &url,
            &[(
                "commits",
                json!({
                    "title": "Commits",
                    "fields": [
                        { "name": "author", "path": "author", "type": "string", "person": "email" },
                        { "name": "lines", "path": "lines", "type": "int" }
                    ]
                }),
            )],
        ),
        &url,
    );
    let metric = created(
        &surfaces
            .put_metric(administrator(), put("Lines", lines_metric()))
            .await,
    );

    let result = surfaces
        .make_metric_personal(administrator(), personal_request(&metric, lines_settings()))
        .await;

    assert_refused(&result, "no time source");
    assert_eq!(personal_of(&surfaces, &metric).await, None);
    server.abort();
}

#[tokio::test]
async fn make_personal_refuses_a_metric_that_was_never_stored() {
    let (surfaces, server) = personal_surfaces(false).await;

    let result = surfaces
        .make_metric_personal(
            administrator(),
            personal_request("absent", lines_settings()),
        )
        .await;

    assert_refused(&result, "was not found");
    server.abort();
}

#[tokio::test]
async fn make_personal_keeps_the_settings_and_says_why_the_preview_run_failed() {
    let (surfaces, server) = personal_surfaces(true).await;
    let metric = created(
        &surfaces
            .put_metric(administrator(), put("Lines", lines_metric()))
            .await,
    );

    let answer = assert_accepted(
        &surfaces
            .make_metric_personal(administrator(), personal_request(&metric, lines_settings()))
            .await,
    );

    assert_eq!(answer["calculation"], "sum");
    assert!(answer["run_error"].is_string(), "{answer}");
    assert!(answer.get("people_with_values").is_none(), "{answer}");
    assert_eq!(
        personal_of(&surfaces, &metric).await,
        Some(lines_settings())
    );
    server.abort();
}

#[tokio::test]
async fn make_not_personal_removes_the_settings_and_keeps_the_grants() {
    let (surfaces, server) = personal_surfaces(false).await;
    let metric = created(
        &surfaces
            .put_metric(administrator(), put("Lines", lines_metric()))
            .await,
    );
    assert_accepted(
        &surfaces
            .make_metric_personal(administrator(), personal_request(&metric, lines_settings()))
            .await,
    );
    assert_accepted(
        &surfaces
            .share_metric(administrator(), to_grantee(&metric, "everyone"))
            .await,
    );

    assert_accepted(
        &surfaces
            .make_metric_not_personal(administrator(), for_metric(&metric))
            .await,
    );

    assert_eq!(personal_of(&surfaces, &metric).await, None);
    let listed = assert_accepted(
        &surfaces
            .list_metric_grants(administrator(), for_metric(&metric))
            .await,
    );
    assert_eq!(listed["grants"].as_array().map(Vec::len), Some(1));
    server.abort();
}

#[tokio::test]
async fn make_not_personal_refuses_a_metric_that_was_never_stored() {
    let result = surfaces()
        .make_metric_not_personal(administrator(), for_metric("absent"))
        .await;

    assert_refused(&result, "was not found");
}

#[tokio::test]
async fn share_then_list_shows_the_grant() {
    let surfaces = surfaces();
    let metric = created(
        &surfaces
            .put_metric(administrator(), put("Lines", metric_body()))
            .await,
    );

    assert_accepted(
        &surfaces
            .share_metric(administrator(), to_grantee(&metric, "everyone"))
            .await,
    );

    let listed = assert_accepted(
        &surfaces
            .list_metric_grants(administrator(), for_metric(&metric))
            .await,
    );
    let grants = listed["grants"]
        .as_array()
        .unwrap_or_else(|| panic!("grants are listed: {listed}"));
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0]["grantee"], "everyone");
    assert_eq!(grants[0]["granted_by"], ADMIN);
    assert!(grants[0]["created_at"].is_string(), "{listed}");
}

#[tokio::test]
async fn unshare_withdraws_the_grant() {
    let surfaces = surfaces();
    let metric = created(
        &surfaces
            .put_metric(administrator(), put("Lines", metric_body()))
            .await,
    );
    assert_accepted(
        &surfaces
            .share_metric(administrator(), to_grantee(&metric, "everyone"))
            .await,
    );

    assert_accepted(
        &surfaces
            .unshare_metric(administrator(), to_grantee(&metric, "everyone"))
            .await,
    );

    let listed = assert_accepted(
        &surfaces
            .list_metric_grants(administrator(), for_metric(&metric))
            .await,
    );
    assert_eq!(listed["grants"], json!([]));
}

#[tokio::test]
async fn share_finds_a_person_in_the_warehouse_and_refuses_a_stranger() {
    let mock = Mock::new();
    mock.add(handlers::provide(vec![1_u64]));
    mock.add(handlers::provide(vec![0_u64]));
    let surfaces = sharing_over(mock.url());
    let metric = created(
        &surfaces
            .put_metric(administrator(), put("Lines", lines_metric()))
            .await,
    );

    assert_accepted(
        &surfaces
            .share_metric(administrator(), to_grantee(&metric, ALICE))
            .await,
    );
    let refused = surfaces
        .share_metric(administrator(), to_grantee(&metric, STRANGER))
        .await;

    assert_refused(&refused, STRANGER);
    let listed = assert_accepted(
        &surfaces
            .list_metric_grants(administrator(), for_metric(&metric))
            .await,
    );
    assert_eq!(listed["grants"].as_array().map(Vec::len), Some(1));
    assert_eq!(listed["grants"][0]["grantee"], ALICE);
}

fn sharing_over(warehouse: &str) -> CustomSurfaces {
    built_with(
        Catalog::fixed(Vec::new()),
        crate::v3::api::Datasets::holding(
            "http://offline.invalid",
            &[("commits", people_commits())],
        ),
        warehouse,
        None,
    )
}

#[tokio::test]
async fn share_refuses_a_grantee_that_is_neither_a_person_nor_everyone() {
    let surfaces = surfaces();
    let metric = created(
        &surfaces
            .put_metric(administrator(), put("Lines", metric_body()))
            .await,
    );

    let result = surfaces
        .share_metric(administrator(), to_grantee(&metric, "the-team"))
        .await;

    assert_refused(&result, "person id or `everyone`");
}

#[tokio::test]
async fn sharing_a_metric_that_was_never_stored_says_so() {
    let result = surfaces()
        .share_metric(administrator(), to_grantee("absent", "everyone"))
        .await;

    assert_refused(&result, "was not found");
}

#[tokio::test]
async fn every_personal_tool_refuses_a_call_without_a_caller() {
    let surfaces = surfaces();
    let metric = created(
        &surfaces
            .put_metric(administrator(), put("Lines", metric_body()))
            .await,
    );

    let refused = [
        surfaces
            .make_metric_personal(parts(None), personal_request(&metric, lines_settings()))
            .await,
        surfaces
            .make_metric_not_personal(parts(None), for_metric(&metric))
            .await,
        surfaces
            .share_metric(parts(None), to_grantee(&metric, "everyone"))
            .await,
        surfaces
            .unshare_metric(parts(None), to_grantee(&metric, "everyone"))
            .await,
        surfaces
            .list_metric_grants(parts(None), for_metric(&metric))
            .await,
    ];

    for result in &refused {
        assert_refused(result, "only an administrator");
    }
}

#[tokio::test]
async fn recalculating_scores_without_an_administrator_is_refused_and_stores_no_run() {
    let surfaces = surfaces();

    let refused = surfaces
        .recalculate_scores(parts(None), Parameters(super::NoWindow {}))
        .await;

    assert_refused(&refused, "only an administrator");
    let stored = surfaces.view(TenantId::TEST).scoring().has_run().await;
    assert!(matches!(stored, Ok(false)), "{stored:?}");
}

#[test]
fn a_config_save_keeps_expected_version_beside_the_config() {
    let Ok(mut body) = serde_json::to_value(crate::v3::domain::scoring::default_formula()) else {
        panic!("the default config encodes");
    };
    body["role_id"] = json!("00000000-0000-4000-8000-0000000000a1");
    body["expected_version"] = json!(2);
    let Ok(saved) = serde_json::from_value::<super::SaveScoringConfig>(body) else {
        panic!("expected_version sits beside the config");
    };
    assert_eq!(saved.expected_version, Some(2));

    let Ok(mut extra) = serde_json::to_value(crate::v3::domain::scoring::default_formula()) else {
        panic!("the default config encodes");
    };
    extra["role_id"] = json!("00000000-0000-4000-8000-0000000000a1");
    extra["not_a_field"] = json!(true);
    assert!(serde_json::from_value::<super::SaveScoringConfig>(extra).is_err());
}

#[tokio::test]
async fn update_role_refuses_a_formula_that_is_not_saved_for_the_role() {
    let surfaces = surfaces();
    let Ok(created) = surfaces
        .view(TenantId::TEST)
        .scoring()
        .create_role("Analyst")
        .await
    else {
        panic!("a role is created");
    };

    let refused = surfaces
        .update_role(
            administrator(),
            Parameters(RoleRename {
                role_id: created.id,
                name: None,
                replace_formula: true,
                formula_id: Some(uuid::Uuid::now_v7()),
            }),
        )
        .await;

    assert_refused(&refused, "formula_id");
    let roles = surfaces
        .view(TenantId::TEST)
        .scoring()
        .list_roles()
        .await
        .ok();
    let link = roles
        .unwrap_or_default()
        .iter()
        .find(|role| role.id == created.id)
        .map(|role| role.formula_id);
    assert_eq!(link, Some(None));
}

fn audited() -> (CustomSurfaces, mpsc::Receiver<Record>) {
    let (emitter, records) = insight_audit::Emitter::recording("insight-v3-core");
    let state = state_with(
        Catalog::fixed(Vec::new()),
        crate::v3::api::Datasets::holding("http://offline.invalid", &[("commits", commits())]),
        "http://clickhouse.invalid",
        None,
    )
    .with_audit(emitter);

    let surfaces = CustomSurfaces::new(Arc::new(state));
    (surfaces, records)
}

fn drained(records: &mut mpsc::Receiver<Record>) -> Vec<Envelope> {
    let mut seen = Vec::new();
    while let Ok(record) = records.try_recv() {
        seen.push(
            record
                .envelope()
                .unwrap_or_else(|error| panic!("a record holds an envelope: {error}")),
        );
    }
    seen
}

#[tokio::test]
async fn a_made_folder_is_audited_once_as_its_person_in_the_tenant() {
    let (surfaces, mut records) = audited();

    let id = made_folder(&surfaces, "Platform").await;

    let seen = drained(&mut records);
    assert_eq!(seen.len(), 1, "one write is one event: {seen:?}");
    let event = &seen[0];
    assert_eq!(event.action, Action::FolderCreated);
    assert_eq!(
        uuid::Uuid::from(event.tenant_id),
        crate::v3::domain::access::TenantId::TEST.uuid()
    );
    assert_eq!(event.actor.id, ADMIN);
    assert_eq!(event.target.target_type, "folder");
    assert_eq!(event.target.id, id);
    assert_eq!(event.details, json!({ "name": "Platform" }));
}

#[tokio::test]
async fn a_put_is_audited_as_created_and_a_replacement_as_updated() {
    let (surfaces, mut records) = audited();

    let id = created(
        &surfaces
            .put_metric(administrator(), put("commits", metric_body()))
            .await,
    );
    assert_accepted(
        &surfaces
            .put_metric(administrator(), replacing(&id, "renamed", metric_body()))
            .await,
    );

    let seen: Vec<(Action, String, String, Value)> = drained(&mut records)
        .into_iter()
        .map(|event| {
            (
                event.action,
                event.target.target_type,
                event.target.id,
                event.details,
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (
                Action::DefinitionCreated,
                "metric".to_owned(),
                id.clone(),
                json!({ "name": "commits" }),
            ),
            (
                Action::DefinitionUpdated,
                "metric".to_owned(),
                id,
                json!({ "name": "renamed" }),
            ),
        ]
    );
}

#[tokio::test]
async fn a_role_update_is_audited_with_the_formula_it_leaves_the_role() {
    let (surfaces, mut records) = audited();
    let Ok(role) = surfaces
        .view(TenantId::TEST)
        .scoring()
        .create_role("Analyst")
        .await
    else {
        panic!("a role is created");
    };

    assert_accepted(
        &surfaces
            .update_role(
                administrator(),
                Parameters(RoleRename {
                    role_id: role.id,
                    name: Some("Lead analyst".to_owned()),
                    replace_formula: true,
                    formula_id: None,
                }),
            )
            .await,
    );

    let seen = drained(&mut records);
    assert_eq!(seen.len(), 1, "one write is one event: {seen:?}");
    assert_eq!(seen[0].action, Action::ScoringRoleUpdated);
    assert_eq!(seen[0].target.id, role.id.to_string());
    assert_eq!(
        seen[0].details,
        json!({ "name": "Lead analyst", "formula_id": null })
    );
}

#[tokio::test]
async fn a_saved_main_role_rule_is_audited_with_the_rule() {
    let (surfaces, mut records) = audited();
    let Ok(role) = surfaces
        .view(TenantId::TEST)
        .scoring()
        .create_role("Analyst")
        .await
    else {
        panic!("a role is created");
    };

    let saved = surfaces
        .set_main_role_rule(
            administrator(),
            Parameters(super::RuleBody {
                source: None,
                field: Some("title".to_owned()),
                cases: vec![super::RuleCaseBody {
                    regex: "analyst".to_owned(),
                    role_id: role.id,
                }],
                default_role_id: None,
            }),
        )
        .await;

    assert_accepted(&saved);
    let seen = drained(&mut records);
    assert_eq!(seen.len(), 1, "one write is one event: {seen:?}");
    assert_eq!(seen[0].action, Action::ScoringRuleSaved);
    assert_eq!(seen[0].details["field"], "title");
    assert_eq!(
        seen[0].details["cases"],
        json!([{ "regex": "analyst", "role_id": role.id }])
    );
    assert_eq!(seen[0].details["default_role_id"], Value::Null);
}

#[tokio::test]
async fn a_refused_write_is_not_audited() {
    let (surfaces, mut records) = audited();

    let folder = surfaces
        .create_folder(administrator(), folder_named("  "))
        .await;
    let metric = surfaces
        .put_metric(administrator(), put("  ", metric_body()))
        .await;
    let stranger = surfaces
        .create_folder(parts(None), folder_named("Platform"))
        .await;

    assert_refused(&folder, "1 to 64 characters");
    assert_eq!(metric.is_error, Some(true), "{metric:?}");
    assert_eq!(stranger.is_error, Some(true), "{stranger:?}");
    assert!(drained(&mut records).is_empty());
}

#[tokio::test]
async fn a_read_is_not_audited() {
    let (surfaces, mut records) = audited();
    let id = created(
        &surfaces
            .put_metric(administrator(), put("commits", metric_body()))
            .await,
    );
    drained(&mut records);

    assert_accepted(&surfaces.list_folders(administrator()).await);
    assert_accepted(
        &surfaces
            .list_definitions(administrator(), listing(DefinitionKind::Metric))
            .await,
    );
    assert_accepted(
        &surfaces
            .get_definition(administrator(), named(DefinitionKind::Metric, &id))
            .await,
    );

    assert!(drained(&mut records).is_empty());
}

mod person_role_rows {
    use chrono::NaiveDate;

    use super::*;
    use crate::v3::domain::scoring::roles::{PersonField, resolve_main_roles};

    const PERSON: &str = "00000000-0000-4000-8000-0000000000e1";
    const OTHER_PERSON: &str = "00000000-0000-4000-8000-0000000000e2";

    fn day(year: i32, month: u32, date: u32) -> NaiveDate {
        let Some(day) = NaiveDate::from_ymd_opt(year, month, date) else {
            panic!("a valid date");
        };
        day
    }

    fn who(person_id: &str) -> Parameters<PersonRef> {
        Parameters(PersonRef {
            person_id: person_id.to_owned(),
        })
    }

    async fn role(surfaces: &CustomSurfaces, name: &str) -> uuid::Uuid {
        let Ok(created) = surfaces
            .view(TenantId::TEST)
            .scoring()
            .create_role(name)
            .await
        else {
            panic!("a role is created");
        };
        created.id
    }

    #[tokio::test]
    async fn listing_a_persons_role_rows_needs_an_administrator() {
        let surfaces = surfaces();

        let refused = surfaces.list_person_roles(parts(None), who(PERSON)).await;

        assert_refused(&refused, "only an administrator");
    }

    #[tokio::test]
    async fn clearing_a_persons_main_role_needs_an_administrator() {
        let surfaces = surfaces();

        let refused = surfaces
            .clear_person_main_role(parts(None), who(PERSON))
            .await;

        assert_refused(&refused, "only an administrator");
    }

    #[tokio::test]
    async fn the_role_rows_of_a_person_show_role_kind_source_and_dates() {
        let surfaces = surfaces();
        let analyst = role(&surfaces, "Analyst").await;
        let reviewer = role(&surfaces, "Reviewer").await;
        let view = surfaces.view(TenantId::TEST);
        let scoring = view.scoring();
        let _ = scoring
            .set_main(PERSON, Some(analyst), day(2026, 3, 2))
            .await;
        let _ = scoring
            .add_additional(PERSON, reviewer, day(2026, 3, 9))
            .await;
        let _ = scoring
            .set_main(OTHER_PERSON, Some(reviewer), day(2026, 3, 2))
            .await;

        let listed = assert_accepted(
            &surfaces
                .list_person_roles(administrator(), who(PERSON))
                .await,
        );

        let Some(rows) = listed["rows"].as_array() else {
            panic!("rows is an array: {listed}");
        };
        assert_eq!(rows.len(), 2, "{listed}");
        assert_eq!(rows[0]["role_id"], json!(analyst));
        assert_eq!(rows[0]["role_name"], "Analyst");
        assert_eq!(rows[0]["kind"], "main");
        assert_eq!(rows[0]["source"], "admin");
        assert!(rows[0]["valid_from"].is_null());
        assert!(rows[0]["valid_to"].is_null());
        assert_eq!(rows[1]["role_name"], "Reviewer");
        assert_eq!(rows[1]["kind"], "additional");
        assert_eq!(rows[1]["valid_from"], "2026-03-09");
    }

    fn main_of(person_id: &str, role_id: uuid::Uuid) -> Parameters<PersonMain> {
        Parameters(PersonMain {
            person_id: person_id.to_owned(),
            role_id: Some(role_id),
        })
    }

    fn link(person_id: &str, role_id: uuid::Uuid) -> Parameters<PersonRoleLink> {
        Parameters(PersonRoleLink {
            person_id: person_id.to_owned(),
            role_id,
        })
    }

    #[tokio::test]
    async fn each_role_tool_refuses_a_person_id_that_is_not_a_person_id() {
        let surfaces = surfaces();
        let analyst = role(&surfaces, "Analyst").await;

        for raw in ["probe-person", "42", ""] {
            let answers = [
                (
                    "set_person_main_role",
                    surfaces
                        .set_person_main_role(administrator(), main_of(raw, analyst))
                        .await,
                ),
                (
                    "list_person_roles",
                    surfaces.list_person_roles(administrator(), who(raw)).await,
                ),
                (
                    "clear_person_main_role",
                    surfaces
                        .clear_person_main_role(administrator(), who(raw))
                        .await,
                ),
                (
                    "add_person_additional_role",
                    surfaces
                        .add_person_additional_role(administrator(), link(raw, analyst))
                        .await,
                ),
                (
                    "remove_person_additional_role",
                    surfaces
                        .remove_person_additional_role(administrator(), link(raw, analyst))
                        .await,
                ),
            ];

            for (tool, answer) in &answers {
                assert_eq!(answer.is_error, Some(true), "{tool} should refuse: {raw:?}");
                assert!(
                    error_text(answer).contains("person_id"),
                    "{tool} should name person_id for {raw:?}: {answer:?}"
                );
            }
        }

        let rows = surfaces
            .view(TenantId::TEST)
            .scoring()
            .assignments()
            .await
            .ok();
        assert_eq!(rows, Some(Vec::new()));
    }

    #[tokio::test]
    async fn a_role_tool_stores_and_reads_the_canonical_person_id() {
        let surfaces = surfaces();
        let analyst = role(&surfaces, "Analyst").await;
        let reviewer = role(&surfaces, "Reviewer").await;
        let spelled = format!(" {} ", PERSON.to_uppercase());

        assert_accepted(
            &surfaces
                .set_person_main_role(administrator(), main_of(&spelled, analyst))
                .await,
        );
        assert_accepted(
            &surfaces
                .add_person_additional_role(administrator(), link(&spelled, reviewer))
                .await,
        );

        let Ok(rows) = surfaces.view(TenantId::TEST).scoring().assignments().await else {
            panic!("assignments read");
        };
        let stored: Vec<&str> = rows.iter().map(|row| row.person_id.as_str()).collect();
        assert_eq!(stored, [PERSON, PERSON]);
        let listed = assert_accepted(
            &surfaces
                .list_person_roles(administrator(), who(&spelled))
                .await,
        );
        assert_eq!(listed["rows"].as_array().map(Vec::len), Some(2), "{listed}");
    }

    #[tokio::test]
    async fn a_person_with_no_rows_lists_none() {
        let listed = assert_accepted(
            &surfaces()
                .list_person_roles(administrator(), who(PERSON))
                .await,
        );

        assert_eq!(listed["rows"], json!([]));
    }

    #[tokio::test]
    async fn clearing_sends_the_person_back_to_the_rule_on_the_next_resolution() {
        let surfaces = surfaces();
        let analyst = role(&surfaces, "Analyst").await;
        let view = surfaces.view(TenantId::TEST);
        let scoring = view.scoring();
        let Ok(mut rule) = scoring.rule().await else {
            panic!("the rule reads");
        };
        rule.default_role_id = Some(analyst);
        let _ = scoring.save_rule(&rule).await;
        let _ = scoring.set_main(PERSON, None, day(2026, 3, 2)).await;

        let cleared = assert_accepted(
            &surfaces
                .clear_person_main_role(administrator(), who(PERSON))
                .await,
        );

        assert_eq!(cleared["cleared"], true, "{cleared}");
        let Ok(rows) = scoring.assignments().await else {
            panic!("assignments read");
        };
        let admin: Vec<_> = rows
            .iter()
            .filter(|row| {
                row.valid_to.is_none()
                    && row.kind == crate::v3::domain::scoring::roles::RoleKind::Main
                    && row.source == crate::v3::domain::scoring::roles::RoleSource::Admin
            })
            .collect();
        assert!(admin.is_empty(), "{rows:?}");
        let people = [PersonField {
            person_id: PERSON.to_owned(),
            value: None,
        }];
        let Ok(resolved) = resolve_main_roles(&rule, &people, &[]) else {
            panic!("the rule resolves");
        };
        let _ = scoring.apply_resolutions(&resolved, day(2026, 3, 3)).await;

        let listed = assert_accepted(
            &surfaces
                .list_person_roles(administrator(), who(PERSON))
                .await,
        );
        let open: Vec<_> = listed["rows"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter(|row| row["valid_to"].is_null())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(open.len(), 1, "{listed}");
        assert_eq!(open[0]["role_id"], json!(analyst));
        assert_eq!(open[0]["source"], "default");
    }

    #[tokio::test]
    async fn clearing_a_main_role_the_rule_gave_changes_nothing_and_says_so() {
        let surfaces = surfaces();
        let analyst = role(&surfaces, "Analyst").await;
        let view = surfaces.view(TenantId::TEST);
        let scoring = view.scoring();
        let Ok(mut rule) = scoring.rule().await else {
            panic!("the rule reads");
        };
        rule.default_role_id = Some(analyst);
        let _ = scoring.save_rule(&rule).await;
        let people = [PersonField {
            person_id: PERSON.to_owned(),
            value: None,
        }];
        let Ok(resolved) = resolve_main_roles(&rule, &people, &[]) else {
            panic!("the rule resolves");
        };
        let _ = scoring.apply_resolutions(&resolved, day(2026, 3, 2)).await;
        let Ok(before) = scoring.assignments().await else {
            panic!("assignments read");
        };

        let answer = assert_accepted(
            &surfaces
                .clear_person_main_role(administrator(), who(PERSON))
                .await,
        );

        assert_eq!(answer["cleared"], false, "{answer}");
        assert!(answer["reason"].is_string(), "{answer}");
        assert_eq!(scoring.assignments().await.ok(), Some(before));
    }

    #[test]
    fn the_scoring_config_tools_state_the_no_value_rules() {
        let tools = CustomSurfaces::scoring_tool_router().list_all();
        for name in ["get_scoring_config", "set_scoring_config"] {
            let Some(tool) = tools.iter().find(|tool| tool.name.as_ref() == name) else {
                panic!("{name} is a tool");
            };
            let Some(description) = tool.description.as_deref() else {
                panic!("{name} has a description");
            };
            assert!(description.contains("no_value"), "{description}");
            assert!(description.contains("not_applicable"), "{description}");
            assert!(description.contains("zero"), "{description}");
            assert!(description.contains("not stated"), "{description}");
            assert!(
                description.contains("An unknown no_value value is refused."),
                "{description}"
            );
            assert!(
                description.contains("metric source has no row in the window"),
                "{description}"
            );
        }
    }

    #[tokio::test]
    async fn an_admin_reads_a_stated_rule_and_an_unstated_metric_has_no_field() {
        let surfaces = surfaces();
        let Ok(mut formula) = serde_json::to_value(crate::v3::domain::scoring::default_formula())
        else {
            panic!("the default formula encodes");
        };
        formula["pillars"][0]["metrics"][0]["no_value"] = json!("zero");
        formula["role_id"] = json!(crate::v3::domain::scoring::IC_ROLE_ID);
        let Ok(request) = serde_json::from_value::<SaveScoringConfig>(formula) else {
            panic!("a stated rule decodes");
        };

        let saved = assert_accepted(
            &surfaces
                .set_scoring_config(administrator(), Parameters(request))
                .await,
        );
        assert!(saved["version"].as_u64().is_some(), "{saved}");

        let read = assert_accepted(
            &surfaces
                .get_scoring_config(
                    administrator(),
                    Parameters(VersionRequest {
                        role_id: crate::v3::domain::scoring::IC_ROLE_ID,
                        version: None,
                    }),
                )
                .await,
        );
        assert_eq!(read["saved"], true, "{read}");
        assert_eq!(
            read["config"]["pillars"][0]["metrics"][0]["no_value"], "zero",
            "{read}"
        );
        assert!(
            read["config"]["pillars"][0]["metrics"][1]
                .get("no_value")
                .is_none(),
            "{read}"
        );
    }

    #[test]
    fn an_unknown_no_value_is_refused_by_the_scoring_config_tool() {
        let Ok(mut formula) = serde_json::to_value(crate::v3::domain::scoring::default_formula())
        else {
            panic!("the default formula encodes");
        };
        formula["pillars"][0]["metrics"][0]["no_value"] = json!("maybe");
        formula["role_id"] = json!(crate::v3::domain::scoring::IC_ROLE_ID);

        let refused = serde_json::from_value::<SaveScoringConfig>(formula);

        let Err(error) = refused else {
            panic!("an unknown no_value is refused");
        };
        let text = error.to_string();
        assert!(
            text.contains("no_value") || text.contains("maybe"),
            "{text}"
        );
    }
}

#[test]
fn a_client_learns_that_dataset_records_arrive_over_http_not_mcp() {
    const RAW_DATA_ROUTE: &str = "POST /api/v3/v1/raw-data";
    let instructions = insight_mcp::ToolSet::instructions(&surfaces());
    let tools = CustomSurfaces::tool_router().list_all();
    let Some(put_dataset) = tools.iter().find(|tool| tool.name == "put_dataset") else {
        panic!("put_dataset is a tool");
    };
    let description = put_dataset.description.as_deref().unwrap_or_default();

    assert!(instructions.contains(RAW_DATA_ROUTE), "{instructions}");
    assert!(description.contains(RAW_DATA_ROUTE), "{description}");
    assert!(description.contains("v3:data-write"), "{description}");
}
