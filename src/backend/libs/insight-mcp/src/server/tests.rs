use std::error::Error;

use axum::body::{Body, to_bytes};
use axum::http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, WWW_AUTHENTICATE};
use axum::http::{HeaderValue, Request};
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Map, Value, json};
use tower::ServiceExt as _;

use super::*;
use crate::grant::{AUTHOR_SCOPE, QUERY_SCOPE, SubjectType};
use crate::resource::{ANALYTICS, V3};
use crate::test_support::{Issuer, TENANT};

type R = Result<(), Box<dyn Error>>;

#[derive(Debug)]
struct Stub {
    tool: &'static str,
    scope: &'static str,
    resource: Resource,
    people_only: bool,
}

const QUERY: Stub = Stub {
    tool: "query_sql",
    scope: QUERY_SCOPE,
    resource: ANALYTICS,
    people_only: true,
};

const AUTHOR: Stub = Stub {
    tool: "put_metric",
    scope: AUTHOR_SCOPE,
    resource: V3,
    people_only: false,
};

impl ToolSet for Stub {
    fn admits(&self, grant: &Grant) -> bool {
        grant.is_administrator()
            && grant.holds(self.scope)
            && (!self.people_only || grant.subject_type() == SubjectType::User)
    }

    fn resource(&self) -> Resource {
        self.resource
    }

    fn tools(&self) -> Vec<Tool> {
        vec![Tool::new(self.tool, "a stub", Arc::new(Map::new()))]
    }

    fn instructions(&self) -> &'static str {
        self.tool
    }

    fn call(
        &self,
        _request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> BoxFuture<'_, Result<CallToolResponse, ErrorData>> {
        let tenant = grant_of(&context).map(|grant| grant.tenant().to_string());
        Box::pin(async move {
            Ok(
                CallToolResult::success(vec![ContentBlock::text(tenant.unwrap_or_default())])
                    .into(),
            )
        })
    }
}

fn served(issuer: &Issuer) -> Router {
    let server = McpServer::new(vec![Arc::new(QUERY), Arc::new(AUTHOR)]);
    router(&issuer.verifier(), &server, &CancellationToken::new())
}

fn request(
    path: &str,
    token: Option<&str>,
    payload: &Value,
) -> Result<Request<Body>, Box<dyn Error>> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(path)
        .header("host", "localhost")
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream");
    if let Some(token) = token {
        builder = builder.header(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}"))?,
        );
    }

    Ok(builder.body(Body::from(payload.to_string()))?)
}

fn listing() -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})
}

fn calling(tool: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": tool, "arguments": {}}})
}

async fn answer(
    router: &Router,
    request: Request<Body>,
) -> Result<(StatusCode, Value), Box<dyn Error>> {
    let response = router.clone().oneshot(request).await?;
    let status = response.status();
    let body = to_bytes(response.into_body(), 64 * 1024).await?;
    let value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body)?
    };

    Ok((status, value))
}

fn tool_names(listed: &Value) -> Vec<String> {
    listed["result"]["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn each_token_lists_only_the_tools_its_scopes_admit() -> R {
    let issuer = Issuer::start().await;
    let router = served(&issuer);
    let cases = [(ANALYTICS, "query_sql"), (V3, "put_metric")];

    for (resource, expected) in cases {
        let token = issuer.sign(&issuer.claims(resource));

        let (status, listed) =
            answer(&router, request(resource.path, Some(&token), &listing())?).await?;

        assert_eq!(status, StatusCode::OK, "{}", resource.path);
        assert_eq!(
            tool_names(&listed),
            [expected],
            "{}: {listed}",
            resource.path
        );
    }

    issuer.stop();
    Ok(())
}

#[tokio::test]
async fn a_tool_outside_the_token_s_scopes_is_unknown_to_it() -> R {
    let issuer = Issuer::start().await;
    let router = served(&issuer);
    let cases = [(ANALYTICS, "put_metric"), (V3, "query_sql")];

    for (resource, forbidden) in cases {
        let token = issuer.sign(&issuer.claims(resource));

        let (status, called) = answer(
            &router,
            request(resource.path, Some(&token), &calling(forbidden))?,
        )
        .await?;

        assert_eq!(status, StatusCode::OK, "{}", resource.path);
        assert!(
            called["error"].is_object() && called["result"].is_null(),
            "{} must not run {forbidden}: {called}",
            resource.path
        );
    }

    issuer.stop();
    Ok(())
}

#[tokio::test]
async fn a_tool_runs_with_the_grant_of_the_token_that_called_it() -> R {
    let issuer = Issuer::start().await;
    let router = served(&issuer);
    let token = issuer.sign(&issuer.claims(V3));

    let (status, called) = answer(
        &router,
        request(V3.path, Some(&token), &calling("put_metric"))?,
    )
    .await?;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        called["result"]["content"][0]["text"],
        TENANT.to_string(),
        "{called}"
    );
    issuer.stop();
    Ok(())
}

#[tokio::test]
async fn an_old_api_token_scope_name_still_opens_the_authoring_tools() -> R {
    let issuer = Issuer::start().await;
    let router = served(&issuer);
    let mut claims = issuer.claims(V3);
    claims["sub_type"] = json!("api_token");
    claims["scope"] = json!("v3:mcp");
    let token = issuer.sign(&claims);

    let (status, listed) = answer(&router, request(V3.path, Some(&token), &listing())?).await?;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(tool_names(&listed), ["put_metric"], "{listed}");
    issuer.stop();
    Ok(())
}

#[tokio::test]
async fn a_token_no_tool_set_admits_is_refused_with_the_scope_of_its_path() -> R {
    let issuer = Issuer::start().await;
    let router = served(&issuer);
    let cases = [
        (ANALYTICS, "roles", json!("user")),
        (ANALYTICS, "sub_type", json!("api_token")),
        (V3, "roles", json!("user")),
        (V3, "scope", json!("openid")),
    ];

    for (resource, claim, value) in cases {
        let mut claims = issuer.claims(resource);
        claims[claim] = value.clone();
        let token = issuer.sign(&claims);

        let response = router
            .clone()
            .oneshot(request(resource.path, Some(&token), &listing())?)
            .await?;

        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "{} {claim}={value}",
            resource.path
        );
        let challenge = response
            .headers()
            .get(WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        assert!(
            challenge.contains(&format!("scope=\"{}\"", resource.scope))
                && challenge.contains("insufficient_scope"),
            "{challenge}"
        );
    }

    issuer.stop();
    Ok(())
}

#[tokio::test]
async fn a_request_without_a_valid_token_for_its_path_is_challenged() -> R {
    let issuer = Issuer::start().await;
    let router = served(&issuer);
    let for_analytics = issuer.sign(&issuer.claims(ANALYTICS));
    let cases = [
        (V3, None),
        (ANALYTICS, None),
        (V3, Some(for_analytics.as_str())),
    ];

    for (resource, token) in cases {
        let response = router
            .clone()
            .oneshot(request(resource.path, token, &listing())?)
            .await?;

        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{}",
            resource.path
        );
        let challenge = response
            .headers()
            .get(WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        assert!(
            challenge.contains(&format!("oauth-protected-resource{}\"", resource.path)),
            "{challenge}"
        );
    }

    issuer.stop();
    Ok(())
}

#[tokio::test]
async fn a_server_mounts_only_the_paths_of_its_tool_sets() -> R {
    let issuer = Issuer::start().await;
    let server = McpServer::new(vec![Arc::new(AUTHOR)]);
    let router = router(&issuer.verifier(), &server, &CancellationToken::new());
    let token = issuer.sign(&issuer.claims(ANALYTICS));

    let response = router
        .oneshot(request(ANALYTICS.path, Some(&token), &listing())?)
        .await?;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    issuer.stop();
    Ok(())
}

fn initializing() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"}
        }
    })
}

#[tokio::test]
async fn each_token_reads_only_the_instructions_of_the_tools_it_may_call() -> R {
    let issuer = Issuer::start().await;
    let router = served(&issuer);
    let cases = [
        (ANALYTICS, "query_sql", "put_metric"),
        (V3, "put_metric", "query_sql"),
    ];

    for (resource, told, withheld) in cases {
        let token = issuer.sign(&issuer.claims(resource));
        let (status, answered) = answer(
            &router,
            request(resource.path, Some(&token), &initializing())?,
        )
        .await?;
        let instructions = answered["result"]["instructions"]
            .as_str()
            .unwrap_or_default();

        assert_eq!(status, StatusCode::OK, "{}: {answered}", resource.path);
        assert!(instructions.contains(told), "{}: {answered}", resource.path);
        assert!(
            !instructions.contains(withheld),
            "{}: {answered}",
            resource.path
        );
    }

    issuer.stop();
    Ok(())
}
