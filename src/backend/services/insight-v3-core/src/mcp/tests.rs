use std::error::Error;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, WWW_AUTHENTICATE};
use axum::http::{HeaderValue, Request, StatusCode};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt as _;

use super::*;
use crate::api::AppState;
use crate::chat::ChatClient;
use crate::config::McpConfig;
use crate::domain::query::metric_query::{MetricRunner, People};
use crate::mcp::test_support::Issuer;
use crate::store::definitions::memory::MemoryDefinitions;
use crate::store::identity::IdentityClient;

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
        MetricRunner::new(client(), People::new("identity")),
        Arc::new(MemoryDefinitions::new()),
        ChatClient::keyless(),
        identity,
        crate::api::Datasets::holding(
            "http://offline.invalid",
            &[(
                "commits",
                serde_json::json!({
                    "title": "Commits",
                    "fields": [{ "name": "day", "path": "day", "type": "datetime" }]
                }),
            )],
        ),
        crate::store::catalog::Catalog::fixed(Vec::new()),
    ));

    tools::CustomSurfaces::new(state, crate::domain::access::TenantId::TEST)
}

fn enabled() -> McpConfig {
    McpConfig {
        enabled: true,
        bind_addr: "127.0.0.1:0".to_owned(),
        public_url: "http://localhost:3000".to_owned(),
        jwks_url: String::new(),
        allow_insecure_private_network: false,
    }
}

fn call(authorization: Option<&str>) -> Result<Request<Body>, Box<dyn Error>> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(auth::MCP_PATH)
        .header("host", "localhost")
        .header("content-type", "application/json");

    if let Some(value) = authorization {
        builder = builder.header(AUTHORIZATION, HeaderValue::from_str(value)?);
    }

    Ok(builder.body(Body::from(
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
    ))?)
}

fn mcp_request(
    token: &str,
    session: Option<&str>,
    payload: &str,
) -> Result<Request<Body>, Box<dyn Error>> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(auth::MCP_PATH)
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
async fn a_disabled_server_binds_nothing_and_reports_success() -> R {
    start(&McpConfig::default(), surfaces(), CancellationToken::new()).await?;

    Ok(())
}

#[tokio::test]
async fn an_enabled_server_with_no_public_url_refuses_to_start() {
    let config = McpConfig {
        enabled: true,
        ..McpConfig::default()
    };

    assert!(
        start(&config, surfaces(), CancellationToken::new())
            .await
            .is_err(),
        "a server with no origin cannot verify a token and must not listen"
    );
}

#[tokio::test]
async fn an_enabled_server_binds_its_address_and_stops_when_cancelled() -> R {
    let cancellation = CancellationToken::new();

    start(&enabled(), surfaces(), cancellation.clone()).await?;
    cancellation.cancel();

    Ok(())
}

#[tokio::test]
async fn a_request_carrying_no_bearer_token_is_challenged() -> R {
    let router = router(&enabled(), surfaces(), CancellationToken::new())?;

    let response = router.oneshot(call(None)?).await?;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let Some(challenge) = response
        .headers()
        .get(WWW_AUTHENTICATE)
        .and_then(|value| value.to_str().ok())
    else {
        panic!("a challenge tells the client where to authorize");
    };
    assert!(
        challenge.contains("oauth-protected-resource/mcp/v3"),
        "{challenge}"
    );
    assert!(challenge.contains(auth::MCP_SCOPE), "{challenge}");

    Ok(())
}

#[tokio::test]
async fn a_request_whose_authorization_is_not_a_bearer_is_challenged() -> R {
    let router = router(&enabled(), surfaces(), CancellationToken::new())?;

    let response = router.oneshot(call(Some("Basic abc"))?).await?;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    Ok(())
}

#[tokio::test]
async fn a_bearer_this_server_cannot_verify_does_not_reach_the_tools() -> R {
    let router = router(&enabled(), surfaces(), CancellationToken::new())?;

    let response = router.oneshot(call(Some("Bearer not-a-token"))?).await?;

    assert!(
        matches!(
            response.status(),
            StatusCode::UNAUTHORIZED | StatusCode::SERVICE_UNAVAILABLE
        ),
        "unexpected status: {}",
        response.status()
    );

    Ok(())
}

#[test]
fn a_bearer_header_yields_its_token_and_anything_else_yields_none() {
    let mut headers = axum::http::HeaderMap::new();
    assert_eq!(auth::bearer_token(&headers), None);

    for value in ["Basic abc", "Bearer ", "Bearer two words", "bearer-abc"] {
        let Ok(header) = HeaderValue::from_str(value) else {
            panic!("the fixture is a valid header value: {value}");
        };
        headers.insert(AUTHORIZATION, header);
        assert_eq!(
            auth::bearer_token(&headers),
            None,
            "should reject: {value:?}"
        );
    }

    headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer abc"));
    assert_eq!(auth::bearer_token(&headers), Some("abc"));
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "the list is the whole tool catalogue"
)]
async fn an_authorized_client_initializes_and_lists_the_tools_over_http() -> R {
    let issuer = Issuer::start().await;
    let config = McpConfig {
        enabled: true,
        bind_addr: "127.0.0.1:0".to_owned(),
        public_url: issuer.origin.clone(),
        jwks_url: String::new(),
        allow_insecure_private_network: true,
    };
    let router = router(&config, surfaces(), CancellationToken::new())?;
    let token = issuer.sign(&issuer.claims());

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
        initialized["result"]["serverInfo"]["name"], "insight-custom-surfaces",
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
async fn a_token_for_the_read_only_server_does_not_open_this_one_over_http() -> R {
    let issuer = Issuer::start().await;
    let config = McpConfig {
        enabled: true,
        bind_addr: "127.0.0.1:0".to_owned(),
        public_url: issuer.origin.clone(),
        jwks_url: String::new(),
        allow_insecure_private_network: true,
    };
    let router = router(&config, surfaces(), CancellationToken::new())?;

    let mut claims = issuer.claims();
    claims["aud"] = serde_json::json!(format!("{}/mcp", issuer.origin));
    claims["scope"] = serde_json::json!("openid mcp:query");
    let token = issuer.sign(&claims);

    let response = router
        .oneshot(mcp_request(
            &token,
            None,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        )?)
        .await?;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    issuer.stop();
    Ok(())
}

#[tokio::test]
async fn a_token_of_another_tenant_is_refused_over_http() -> R {
    let issuer = Issuer::start().await;
    let config = McpConfig {
        enabled: true,
        bind_addr: "127.0.0.1:0".to_owned(),
        public_url: issuer.origin.clone(),
        jwks_url: String::new(),
        allow_insecure_private_network: true,
    };

    for tenant in [
        uuid::Uuid::now_v7().to_string(),
        uuid::Uuid::nil().to_string(),
        "not-a-tenant".to_owned(),
    ] {
        let router = router(&config, surfaces(), CancellationToken::new())?;
        let mut claims = issuer.claims();
        claims["tenant_id"] = serde_json::json!(tenant);
        let token = issuer.sign(&claims);

        let response = router
            .oneshot(mcp_request(
                &token,
                None,
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
            )?)
            .await?;

        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "should refuse: {tenant}"
        );
    }

    issuer.stop();
    Ok(())
}

#[tokio::test]
async fn an_administrator_declares_a_dataset_over_http() -> R {
    let issuer = Issuer::start().await;
    let config = McpConfig {
        enabled: true,
        bind_addr: "127.0.0.1:0".to_owned(),
        public_url: issuer.origin.clone(),
        jwks_url: String::new(),
        allow_insecure_private_network: true,
    };
    let router = router(&config, surfaces(), CancellationToken::new())?;
    let token = issuer.sign(&issuer.claims());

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
