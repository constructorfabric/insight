use std::error::Error;
use std::sync::Arc;

use authn_resolver_sdk::{
    AuthNResolverClient, AuthNResolverError, AuthenticationResult, ClientCredentialsRequest,
};
use axum::body::{Body, to_bytes};
use axum::http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use axum::http::{HeaderValue, Request, Response, StatusCode};
use axum::routing::any;
use secrecy::SecretString;
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt as _;

use insight_mcp::test_support::Issuer;

use crate::config::SqlApiConfig;
use crate::sql_explorer::executor::{MAX_RESULT_BYTES, MAX_SQL_BYTES, QueryExecutor, QueryFailure};
use crate::sql_explorer::{start, validate_config};

use super::{McpConfig, QuerySqlRequest, SqlExplorer, router};

async fn spawn_app(app: axum::Router) -> anyhow::Result<(String, JoinHandle<()>)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    Ok((format!("http://{address}"), server))
}

async fn spawn_clickhouse(
    status: StatusCode,
    body: Vec<u8>,
) -> anyhow::Result<(SqlExplorer, JoinHandle<()>)> {
    let app = axum::Router::new().fallback(any(move || {
        let body = body.clone();
        async move {
            Response::builder()
                .status(status)
                .body(Body::from(body))
                .unwrap_or_else(|_| Response::new(Body::empty()))
        }
    }));
    let (url, server) = spawn_app(app).await?;
    let client = insight_clickhouse::Client::new(insight_clickhouse::Config::new(url, "gold"));

    Ok((SqlExplorer::new(QueryExecutor::new(client, 1)), server))
}

fn mcp_config() -> McpConfig {
    McpConfig {
        enabled: true,
        query_sql_enabled: true,
        bind_addr: "127.0.0.1:0".to_owned(),
        public_url: "http://localhost:3000".to_owned(),
        jwks_url: String::new(),
        allow_insecure_private_network: false,
        max_concurrent_queries: 2,
        clickhouse_user: "test_mcp".to_owned(),
        clickhouse_password: SecretString::from("test-password".to_owned()),
    }
}

fn assert_tool_error_contains(result: &rmcp::model::CallToolResult, expected: &str) {
    assert_eq!(result.is_error, Some(true));
    let encoded = serde_json::to_string(result).unwrap_or_default();
    assert!(
        encoded.contains(expected),
        "expected {expected:?} in {encoded}"
    );
}

#[tokio::test]
async fn query_sql_returns_structured_clickhouse_json() -> anyhow::Result<()> {
    let body = serde_json::to_vec(&json!({
        "meta": [{"name": "answer", "type": "UInt8"}],
        "data": [{"answer": 1}],
        "rows": 1
    }))?;
    let (explorer, server) = spawn_clickhouse(StatusCode::OK, body).await?;

    let result = explorer
        .run_query_sql("SELECT 1 AS answer".to_owned())
        .await;

    assert_eq!(result.is_error, Some(false));
    assert_eq!(
        result
            .structured_content
            .as_ref()
            .and_then(|value| value["row_count"].as_u64()),
        Some(1)
    );
    assert_eq!(
        result
            .structured_content
            .as_ref()
            .map(|value| &value["rows"][0]["answer"]),
        Some(&json!(1))
    );
    let direct = explorer
        .query_sql(rmcp::handler::server::wrapper::Parameters(
            QuerySqlRequest {
                sql: "SELECT 1 AS answer".to_owned(),
            },
        ))
        .await;
    assert_eq!(direct.is_error, Some(false));
    server.abort();
    Ok(())
}

#[tokio::test]
async fn query_sql_rejects_invalid_and_oversized_input() {
    let client = insight_clickhouse::Client::new(insight_clickhouse::Config::new(
        "http://127.0.0.1:1",
        "gold",
    ));
    let explorer = SqlExplorer::new(QueryExecutor::new(client, 1));

    let invalid = explorer
        .run_query_sql("DROP TABLE gold.events".to_owned())
        .await;
    assert_tool_error_contains(&invalid, "SELECT or WITH");
    let oversized = explorer.run_query_sql("x".repeat(MAX_SQL_BYTES + 1)).await;
    assert_tool_error_contains(&oversized, "request limit");
}

#[tokio::test]
async fn query_execution_reports_busy_backend_and_response_failures() -> anyhow::Result<()> {
    let client = insight_clickhouse::Client::new(insight_clickhouse::Config::new(
        "http://127.0.0.1:1",
        "gold",
    ));
    let busy = SqlExplorer::new(QueryExecutor::new(client, 0))
        .executor
        .query("SELECT 1".to_owned(), None, Ok)
        .await;
    assert!(matches!(busy, Err(QueryFailure::Busy)));

    let (invalid, invalid_server) = spawn_clickhouse(StatusCode::OK, b"not-json".to_vec()).await?;
    assert!(matches!(
        invalid
            .executor
            .query("SELECT 1".to_owned(), None, Ok)
            .await,
        Err(QueryFailure::InvalidResponse(_))
    ));
    invalid_server.abort();

    let (failed, failed_server) =
        spawn_clickhouse(StatusCode::INTERNAL_SERVER_ERROR, Vec::new()).await?;
    assert!(matches!(
        failed.executor.query("SELECT 1".to_owned(), None, Ok).await,
        Err(QueryFailure::ClickHouse(_))
    ));
    failed_server.abort();

    let (large, large_server) =
        spawn_clickhouse(StatusCode::OK, vec![b'x'; MAX_RESULT_BYTES + 1]).await?;
    assert!(matches!(
        large.executor.query("SELECT 1".to_owned(), None, Ok).await,
        Err(QueryFailure::ResultTooLarge)
    ));
    large_server.abort();
    Ok(())
}

#[test]
fn configuration_requires_a_complete_safe_origin_and_credentials() {
    let mut config = mcp_config();
    assert!(validate_config(&config, &SqlApiConfig::default()).is_ok());
    assert!(validate_config(&McpConfig::default(), &SqlApiConfig::default()).is_ok());

    config.bind_addr = "not-an-address".to_owned();
    assert!(validate_config(&config, &SqlApiConfig::default()).is_err());
    config = mcp_config();
    config.public_url = "http://insight.example".to_owned();
    assert!(validate_config(&config, &SqlApiConfig::default()).is_err());
    config = mcp_config();
    config.max_concurrent_queries = 0;
    assert!(validate_config(&config, &SqlApiConfig::default()).is_err());
    config = mcp_config();
    config.clickhouse_user = "  ".to_owned();
    assert!(validate_config(&config, &SqlApiConfig::default()).is_err());
    config = mcp_config();
    config.clickhouse_password = SecretString::from(String::new());
    assert!(validate_config(&config, &SqlApiConfig::default()).is_err());
}

#[test]
fn an_mcp_server_without_query_sql_needs_no_clickhouse_credentials() {
    let mut config = mcp_config();
    config.query_sql_enabled = false;
    config.clickhouse_password = SecretString::from(String::new());

    assert!(validate_config(&config, &SqlApiConfig::default()).is_ok());
    assert!(validate_config(&config, &SqlApiConfig { enabled: true }).is_err());
}

struct NoAuthN;

#[async_trait::async_trait]
impl AuthNResolverClient for NoAuthN {
    async fn authenticate(&self, _: &str) -> Result<AuthenticationResult, AuthNResolverError> {
        Err(AuthNResolverError::NoPluginAvailable)
    }

    async fn exchange_client_credentials(
        &self,
        _: &ClientCredentialsRequest,
    ) -> Result<AuthenticationResult, AuthNResolverError> {
        Err(AuthNResolverError::NoPluginAvailable)
    }
}

#[tokio::test]
async fn start_accepts_valid_configuration_and_cancellation() -> anyhow::Result<()> {
    let cancellation = CancellationToken::new();

    start(
        &mcp_config(),
        &SqlApiConfig::default(),
        Arc::new(NoAuthN),
        None,
        "http://127.0.0.1:1",
        "gold",
        cancellation.clone(),
    )
    .await?;
    cancellation.cancel();
    tokio::task::yield_now().await;
    Ok(())
}

#[test]
fn backend_failures_have_a_generic_public_message() {
    let clickhouse_failure = QueryFailure::ClickHouse(clickhouse::error::Error::BadResponse(
        "private backend diagnostic".to_owned(),
    ));
    let parse_error = serde_json::Error::io(std::io::Error::other("private JSON diagnostic"));
    let json_failure = QueryFailure::InvalidResponse(parse_error);

    assert_eq!(
        clickhouse_failure.public_message(),
        "query execution failed"
    );
    assert_eq!(json_failure.public_message(), "query execution failed");
    assert!(
        !clickhouse_failure
            .public_message()
            .contains("private backend diagnostic")
    );
    assert!(!json_failure.public_message().contains("JSON"));
}

#[test]
fn bounded_query_failures_have_stable_public_messages() {
    assert_eq!(
        QueryFailure::Busy.public_message(),
        "the SQL explorer is busy; retry shortly"
    );
    assert_eq!(
        QueryFailure::ResultTooLarge.public_message(),
        "query result exceeded the response limit"
    );
    assert_eq!(QueryFailure::Timeout.public_message(), "query timed out");
}

type R = Result<(), Box<dyn Error>>;

fn one_server(issuer: &Issuer, query_sql: bool) -> Result<axum::Router, Box<dyn Error>> {
    let client = insight_clickhouse::Client::new(insight_clickhouse::Config::new(
        "http://127.0.0.1:1",
        "gold",
    ));
    let mut sets: Vec<Arc<dyn insight_mcp::ToolSet>> =
        vec![insight_v3_core::test_support::offline_mcp_tools()?];
    if query_sql {
        sets.push(Arc::new(SqlExplorer::new(QueryExecutor::new(client, 1))));
    }
    let config = McpConfig {
        public_url: issuer.origin.clone(),
        allow_insecure_private_network: true,
        ..mcp_config()
    };

    Ok(router(&config, sets, &CancellationToken::new())?)
}

async fn listed_tools(
    router: &axum::Router,
    path: &str,
    token: &str,
) -> Result<Vec<String>, Box<dyn Error>> {
    let request = Request::builder()
        .method("POST")
        .uri(path)
        .header("host", "localhost")
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}"))?,
        )
        .body(Body::from(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        ))?;
    let response = router.clone().oneshot(request).await?;
    assert_eq!(response.status(), StatusCode::OK, "{path}");
    let body = to_bytes(response.into_body(), 512 * 1024).await?;
    let listed: Value = serde_json::from_slice(&body)?;

    Ok(listed["result"]["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default())
}

#[tokio::test]
async fn one_server_serves_query_sql_at_mcp_and_the_v3_tools_at_mcp_v3() -> R {
    let issuer = Issuer::start().await;
    let router = one_server(&issuer, true)?;
    let for_analytics = issuer.sign(&issuer.claims(insight_mcp::ANALYTICS));
    let for_v3 = issuer.sign(&issuer.claims(insight_mcp::V3));

    let at_analytics = listed_tools(&router, "/mcp", &for_analytics).await?;
    let at_v3 = listed_tools(&router, "/mcp/v3", &for_v3).await?;

    assert_eq!(at_analytics, ["query_sql"]);
    assert!(at_v3.iter().any(|tool| tool == "put_metric"), "{at_v3:?}");
    assert!(!at_v3.iter().any(|tool| tool == "query_sql"), "{at_v3:?}");
    issuer.stop();
    Ok(())
}

#[tokio::test]
async fn an_existing_v3_api_token_client_works_unchanged() -> R {
    let issuer = Issuer::start().await;
    let router = one_server(&issuer, true)?;
    let mut claims = issuer.claims(insight_mcp::V3);
    claims["sub_type"] = json!("api_token");
    claims["scope"] = json!("mcp:author v3:data-write");
    let token = issuer.sign(&claims);

    let at_v3 = listed_tools(&router, "/mcp/v3", &token).await?;

    assert!(at_v3.iter().any(|tool| tool == "put_dataset"), "{at_v3:?}");
    issuer.stop();
    Ok(())
}

#[tokio::test]
async fn with_query_sql_off_only_the_v3_path_is_mounted() -> R {
    let issuer = Issuer::start().await;
    let router = one_server(&issuer, false)?;
    let for_v3 = issuer.sign(&issuer.claims(insight_mcp::V3));
    let for_analytics = issuer.sign(&issuer.claims(insight_mcp::ANALYTICS));

    let at_v3 = listed_tools(&router, "/mcp/v3", &for_v3).await?;
    let unmounted = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header("host", "localhost")
                .header(CONTENT_TYPE, "application/json")
                .header(ACCEPT, "application/json, text/event-stream")
                .header(
                    AUTHORIZATION,
                    HeaderValue::from_str(&format!("Bearer {for_analytics}"))?,
                )
                .body(Body::from(
                    r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
                ))?,
        )
        .await?;

    assert!(at_v3.iter().any(|tool| tool == "put_metric"), "{at_v3:?}");
    assert_eq!(unmounted.status(), StatusCode::NOT_FOUND);
    issuer.stop();
    Ok(())
}

async fn rpc(
    router: &axum::Router,
    path: &str,
    token: &str,
    payload: &Value,
) -> Result<(StatusCode, Value), Box<dyn Error>> {
    let request = Request::builder()
        .method("POST")
        .uri(path)
        .header("host", "localhost")
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}"))?,
        )
        .body(Body::from(payload.to_string()))?;
    let response = router.clone().oneshot(request).await?;
    let status = response.status();
    let body = to_bytes(response.into_body(), 512 * 1024).await?;
    let answered = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body)?
    };

    Ok((status, answered))
}

#[tokio::test]
async fn a_client_at_mcp_reads_the_query_sql_instructions_and_calls_the_tool() -> R {
    let issuer = Issuer::start().await;
    let router = one_server(&issuer, true)?;
    let token = issuer.sign(&issuer.claims(insight_mcp::ANALYTICS));
    let initialize = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"}
        }
    });
    let call = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {"name": "query_sql", "arguments": {"sql": "DROP TABLE gold.events"}}
    });

    let (_, initialized) = rpc(&router, "/mcp", &token, &initialize).await?;
    let (_, called) = rpc(&router, "/mcp", &token, &call).await?;

    let instructions = initialized["result"]["instructions"]
        .as_str()
        .unwrap_or_default();
    assert!(instructions.contains("query_sql"), "{initialized}");
    assert!(!instructions.contains("put_metric"), "{initialized}");
    assert_eq!(called["result"]["isError"], true, "{called}");
    assert!(
        called["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .contains("SELECT or WITH"),
        "{called}"
    );
    issuer.stop();
    Ok(())
}

#[tokio::test]
async fn a_server_with_no_tool_set_mounts_no_path() -> R {
    let issuer = Issuer::start().await;
    let config = McpConfig {
        public_url: issuer.origin.clone(),
        allow_insecure_private_network: true,
        ..mcp_config()
    };
    let router = router(&config, Vec::new(), &CancellationToken::new())?;
    let token = issuer.sign(&issuer.claims(insight_mcp::V3));
    let listing = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});

    for path in ["/mcp", "/mcp/v3"] {
        let (status, _) = rpc(&router, path, &token, &listing).await?;

        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
    }
    issuer.stop();
    Ok(())
}
