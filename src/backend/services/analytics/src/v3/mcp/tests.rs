use std::error::Error;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use axum::http::{HeaderValue, Request, StatusCode};
use serde_json::Value;
use tower::ServiceExt as _;

use insight_mcp::test_support::Issuer;

use super::*;
use crate::v3::api::AppState;
use crate::v3::chat::ChatClient;
use crate::v3::domain::query::metric_query::{People, Warehouse};
use crate::v3::store::definitions::memory::MemoryDefinitions;
use crate::v3::store::identity::IdentityClient;

type R = Result<(), Box<dyn Error>>;

fn surfaces() -> tools::CustomSurfaces {
    let client = || {
        insight_clickhouse::Client::new(insight_clickhouse::Config::new(
            "http://clickhouse.invalid",
            "insight",
        ))
    };

    let Ok(identity) = IdentityClient::new("http://identity.invalid") else {
        panic!("a plain http base URL builds an identity client");
    };

    let state = Arc::new(AppState::new(
        Warehouse::for_tests(client(), People::new("identity")),
        Arc::new(MemoryDefinitions::new()),
        ChatClient::keyless(),
        identity,
        crate::v3::api::Datasets::holding(
            "http://offline.invalid",
            &[(
                "commits",
                serde_json::json!({
                    "title": "Commits",
                    "fields": [{ "name": "day", "path": "day", "type": "datetime" }]
                }),
            )],
        ),
        crate::v3::store::catalog::Catalog::fixed(Vec::new()),
    ));

    tools::CustomSurfaces::new(state)
}

/// An administrator's token claims in the tenant the fixtures hold their data in.
fn claims(issuer: &Issuer) -> Value {
    let mut claims = issuer.claims(insight_mcp::V3);
    claims["tenant_id"] = serde_json::json!(crate::v3::domain::access::TenantId::TEST.to_string());
    claims
}

fn mcp_request(
    token: &str,
    session: Option<&str>,
    payload: &str,
) -> Result<Request<Body>, Box<dyn Error>> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(insight_mcp::V3.path)
        .header("host", "localhost")
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}"))?,
        );

    if let Some(session) = session {
        builder = builder.header("mcp-session-id", HeaderValue::from_str(session)?);
    }

    Ok(builder.body(Body::from(payload.to_owned()))?)
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the list is the whole tool catalogue"
)]
async fn an_authorized_client_initializes_and_lists_the_tools_over_http() -> R {
    let issuer = Issuer::start().await;
    let router = router(&issuer, surfaces());
    let token = issuer.sign(&claims(&issuer));

    let initialize = router
        .clone()
        .oneshot(mcp_request(
            &token,
            None,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test-client","version":"0.0.0"}}}"#,
        )?)
        .await?;

    assert_eq!(
        initialize.status(),
        StatusCode::OK,
        "initialize should be accepted for a valid token"
    );
    assert!(
        !initialize.headers().contains_key("mcp-session-id"),
        "a stateless transport hands out no session"
    );

    let body = to_bytes(initialize.into_body(), 64 * 1024).await?;
    let initialized: Value = serde_json::from_slice(&body)?;
    assert_eq!(
        initialized["result"]["serverInfo"]["name"], "insight-mcp",
        "{initialized}"
    );

    let listed = router
        .oneshot(mcp_request(
            &token,
            None,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        )?)
        .await?;

    assert_eq!(listed.status(), StatusCode::OK);
    let body = to_bytes(listed.into_body(), 256 * 1024).await?;
    let listed: Value = serde_json::from_slice(&body)?;

    let Some(tools) = listed["result"]["tools"].as_array() else {
        panic!("tools/list returns an array: {listed}");
    };
    let mut names: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    names.sort_unstable();

    assert_eq!(
        names,
        [
            "add_person_additional_role",
            "add_to_folder",
            "arrange_dashboard",
            "clear_person_main_role",
            "create_alert",
            "create_folder",
            "create_role",
            "delete_alert",
            "delete_definition",
            "delete_role",
            "describe_tables",
            "get_alert",
            "get_definition",
            "get_main_role_rule",
            "get_scoring_config",
            "list_alert_destinations",
            "list_alert_notifications",
            "list_alerts",
            "list_datasets",
            "list_definitions",
            "list_folders",
            "list_metric_grants",
            "list_person_roles",
            "list_roles",
            "list_scoring_configs",
            "list_tables",
            "list_tags",
            "make_metric_not_personal",
            "make_metric_personal",
            "preview_alert",
            "put_dashboard",
            "put_dataset",
            "put_metric",
            "put_records",
            "put_widget",
            "recalculate_scores",
            "remove_from_folder",
            "remove_person_additional_role",
            "run_metric",
            "search_definitions",
            "set_alert_enabled",
            "set_dashboard_tags",
            "set_main_role_rule",
            "set_person_main_role",
            "set_scoring_config",
            "share_metric",
            "unshare_metric",
            "update_alert",
            "update_role",
        ],
        "{listed}"
    );

    assert_create_alert_describes_the_condition(tools);

    issuer.stop();
    Ok(())
}

fn assert_create_alert_describes_the_condition(tools: &[Value]) {
    let schema = tools
        .iter()
        .find(|tool| tool["name"] == "create_alert")
        .map(|tool| tool["inputSchema"].clone())
        .unwrap_or_default();

    for property in [
        "rows", "where", "all", "any", "not", "column", "op", "value",
    ] {
        assert!(
            declares_property(&schema, property),
            "create_alert should declare `{property}`: {schema}"
        );
    }
    let written = schema.to_string();
    for operator in [
        "\"not_in\"",
        "\"older_than\"",
        "\"between\"",
        "\"ends_with\"",
    ] {
        assert!(
            written.contains(operator),
            "create_alert should name the operator {operator}: {written}"
        );
    }
}

fn declares_property(schema: &Value, name: &str) -> bool {
    match schema {
        Value::Object(object) => {
            object
                .get("properties")
                .and_then(Value::as_object)
                .is_some_and(|properties| properties.contains_key(name))
                || object.values().any(|inner| declares_property(inner, name))
        }
        Value::Array(items) => items.iter().any(|inner| declares_property(inner, name)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => false,
    }
}

#[tokio::test]
async fn an_administrator_declares_a_dataset_over_http() -> R {
    let issuer = Issuer::start().await;
    let router = router(&issuer, surfaces());
    let token = issuer.sign(&claims(&issuer));

    let declared = router
        .oneshot(mcp_request(
            &token,
            None,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"put_dataset","arguments":{"name":"commits","body":{"title":"Commits","fields":[{"name":"day","path":"day","type":"datetime"},{"name":"lines","path":"lines","type":"int"}]}}}}"#,
        )?)
        .await?;

    assert_eq!(declared.status(), StatusCode::OK);
    let body = to_bytes(declared.into_body(), 64 * 1024).await?;
    let declared: Value = serde_json::from_slice(&body)?;
    assert_ne!(declared["result"]["isError"], true, "{declared}");
    assert_eq!(
        declared["result"]["structuredContent"]["declaration"]["fields"][1]["name"], "lines",
        "{declared}"
    );

    issuer.stop();
    Ok(())
}

async fn tool_call(
    router: &axum::Router,
    token: &str,
    tool: &str,
    arguments: &Value,
) -> Result<Value, Box<dyn Error>> {
    let payload = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": tool, "arguments": arguments},
    });
    let response = router
        .clone()
        .oneshot(mcp_request(token, None, &payload.to_string())?)
        .await?;
    assert_eq!(response.status(), StatusCode::OK, "{tool}");
    let body = to_bytes(response.into_body(), 256 * 1024).await?;

    Ok(serde_json::from_slice::<Value>(&body)?["result"].clone())
}

#[tokio::test]
async fn a_token_of_tenant_b_reaches_none_of_tenant_a_s_definitions() -> R {
    let issuer = Issuer::start().await;
    let router = router(&issuer, surfaces());
    let tenant_a = issuer.sign(&claims(&issuer));
    let mut claims_b = claims(&issuer);
    claims_b["tenant_id"] = serde_json::json!(uuid::Uuid::now_v7().to_string());
    let tenant_b = issuer.sign(&claims_b);
    let metric = serde_json::json!({
        "name": "Per day",
        "body": {
            "dataset": "commits",
            "fields": [
                {"field": "day", "type": "string", "as_name": "day"},
                {"field": "day", "type": "string", "agg": "count", "as_name": "total"}
            ],
            "group_by": ["day"]
        }
    });
    let created = tool_call(&router, &tenant_a, "put_metric", &metric).await?;
    assert_ne!(created["isError"], true, "{created}");
    let Some(id) = created["structuredContent"]["id"].as_str() else {
        panic!("put_metric answers an id: {created}");
    };
    let by_id = serde_json::json!({"kind": "metric", "id": id});

    let listed = tool_call(
        &router,
        &tenant_b,
        "list_definitions",
        &serde_json::json!({"kind": "metric"}),
    )
    .await?;
    let read = tool_call(&router, &tenant_b, "get_definition", &by_id).await?;
    let deleted = tool_call(&router, &tenant_b, "delete_definition", &by_id).await?;

    assert_eq!(listed["structuredContent"]["total"], 0, "{listed}");
    assert_eq!(read["isError"], true, "{read}");
    assert_eq!(deleted["isError"], true, "{deleted}");
    let kept = tool_call(&router, &tenant_a, "get_definition", &by_id).await?;
    assert_eq!(kept["structuredContent"]["name"], "Per day", "{kept}");

    issuer.stop();
    Ok(())
}

#[tokio::test]
async fn an_api_token_with_the_old_scope_names_still_authors_and_writes_data() -> R {
    let issuer = Issuer::start().await;
    let router = router(&issuer, surfaces());
    let token_with = |scope: &str| {
        let mut claims = claims(&issuer);
        claims["sub_type"] = serde_json::json!("api_token");
        claims["scope"] = serde_json::json!(scope);
        issuer.sign(&claims)
    };
    let declaration = serde_json::json!({
        "name": "commits",
        "body": {"title": "Commits", "fields": [{"name": "day", "path": "day", "type": "datetime"}]}
    });

    let written = tool_call(
        &router,
        &token_with("v3:mcp v3:data-write"),
        "put_dataset",
        &declaration,
    )
    .await?;
    let refused = tool_call(&router, &token_with("v3:mcp"), "put_dataset", &declaration).await?;

    assert_ne!(written["isError"], true, "{written}");
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(refused.to_string().contains("v3:data-write"), "{refused}");
    issuer.stop();
    Ok(())
}
