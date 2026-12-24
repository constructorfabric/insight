use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use futures::future::BoxFuture;
use rmcp::handler::server::common::reject_cursor;
use rmcp::model::{
    CacheScope, CallToolRequestParams, CallToolResponse, DiscoverResult, Implementation,
    InitializeRequestParams, InitializeResult, ListToolsResult, PaginatedRequestParams,
    ProtocolVersion, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use tokio_util::sync::CancellationToken;

use crate::grant::Grant;
use crate::resource::Resource;
use crate::verifier::{AuthFailure, TokenVerifier, bearer_token, forwarded_host};

#[cfg(test)]
mod tests;

const MAX_REQUEST_BODY_BYTES: usize = 1024 * 1024;

/// A group of MCP tools that share one access rule.
pub trait ToolSet: Send + Sync + 'static {
    /// Whether the holder of `grant` may list and call these tools.
    fn admits(&self, grant: &Grant) -> bool;

    /// The MCP path that serves these tools.
    fn resource(&self) -> Resource;

    fn tools(&self) -> Vec<Tool>;

    /// What the server tells a client about these tools.
    fn instructions(&self) -> &'static str;

    /// Runs one of `tools()`. The server calls it only for a grant this set admits.
    fn call(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> BoxFuture<'_, Result<CallToolResponse, ErrorData>>;
}

struct Served {
    set: Arc<dyn ToolSet>,
    tools: Vec<Tool>,
}

impl Served {
    fn has(&self, name: &str) -> bool {
        self.tools.iter().any(|tool| tool.name == name)
    }
}

/// One MCP server over every tool set; a token sees only the sets that admit it.
#[derive(Clone)]
pub struct McpServer {
    sets: Arc<[Served]>,
}

impl std::fmt::Debug for McpServer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpServer")
            .field("sets", &self.sets.len())
            .finish_non_exhaustive()
    }
}

impl McpServer {
    #[must_use]
    pub fn new(sets: Vec<Arc<dyn ToolSet>>) -> Self {
        let sets = sets
            .into_iter()
            .map(|set| Served {
                tools: set.tools(),
                set,
            })
            .collect();

        Self { sets }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.sets.is_empty()
    }

    fn admits(&self, grant: &Grant) -> bool {
        self.sets.iter().any(|served| served.set.admits(grant))
    }

    fn admitted<'a>(&'a self, grant: &'a Grant) -> impl Iterator<Item = &'a Served> {
        self.sets.iter().filter(|served| served.set.admits(grant))
    }

    fn resources(&self) -> Vec<Resource> {
        let mut resources: Vec<Resource> = Vec::new();
        for served in self.sets.iter() {
            let resource = served.set.resource();
            if !resources.contains(&resource) {
                resources.push(resource);
            }
        }

        resources
    }

    fn instructions_for(&self, grant: Option<&Grant>) -> Option<String> {
        let admitted: Vec<&str> = self
            .admitted(grant?)
            .map(|served| served.set.instructions())
            .collect();

        (!admitted.is_empty()).then(|| admitted.join("\n\n"))
    }
}

fn grant_of(context: &RequestContext<RoleServer>) -> Option<&Grant> {
    context.extensions.get::<Parts>()?.extensions.get::<Grant>()
}

fn unknown_tool() -> ErrorData {
    ErrorData::invalid_params("tool not found", None)
}

impl ServerHandler for McpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new("insight-mcp", env!("CARGO_PKG_VERSION")).with_title("Insight MCP"),
        )
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "rmcp's ServerHandler declares initialize async"
    )]
    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<InitializeResult, ErrorData> {
        context.peer.set_peer_info(request.clone());
        let mut result = self.negotiate_initialize(&request)?;
        result.instructions = self.instructions_for(grant_of(&context));

        Ok(result)
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "rmcp's ServerHandler declares discover async"
    )]
    async fn discover(
        &self,
        context: RequestContext<RoleServer>,
    ) -> Result<DiscoverResult, ErrorData> {
        let mut info = self.get_info();
        info.instructions = self.instructions_for(grant_of(&context));

        Ok(DiscoverResult::from_server_info(
            self.supported_protocol_versions().into_owned(),
            info,
        ))
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "rmcp's ServerHandler declares list_tools async"
    )]
    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        reject_cursor(request.as_ref())?;
        let supports_cache_hints = context
            .protocol_version()
            .is_some_and(|version| version >= ProtocolVersion::V_2026_07_28);

        let tools = match grant_of(&context) {
            Some(grant) => self
                .admitted(grant)
                .flat_map(|served| served.tools.iter().cloned())
                .collect(),
            None => Vec::new(),
        };

        let mut listed = ListToolsResult::with_all_items(tools);
        if supports_cache_hints {
            listed.ttl_ms = Some(0);
            listed.cache_scope = Some(CacheScope::Private);
        }
        Ok(listed)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let Some(grant) = grant_of(&context) else {
            return Err(unknown_tool());
        };
        let Some(served) = self
            .admitted(grant)
            .find(|served| served.has(&request.name))
        else {
            return Err(unknown_tool());
        };
        let set = Arc::clone(&served.set);

        set.call(request, context).await
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.sets
            .iter()
            .flat_map(|served| served.tools.iter())
            .find(|tool| tool.name == name)
            .cloned()
    }
}

#[derive(Clone)]
struct Gate {
    verifier: TokenVerifier,
    server: McpServer,
    resource: Resource,
}

/// The MCP routes: one per path a tool set serves, each accepting only tokens whose audience names it.
pub fn router(
    verifier: &TokenVerifier,
    server: &McpServer,
    cancellation: &CancellationToken,
) -> Router {
    let mut allowed_hosts = vec!["localhost".to_owned()];
    if let Some(public) = verifier.public_host() {
        allowed_hosts.push(public.to_owned());
    }

    let handler = server.clone();
    let service: StreamableHttpService<McpServer, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(handler.clone()),
        Arc::default(),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .with_allowed_hosts(allowed_hosts)
            .with_max_request_body_bytes(MAX_REQUEST_BODY_BYTES)
            .with_cancellation_token(cancellation.child_token()),
    );

    server
        .resources()
        .into_iter()
        .fold(Router::new(), |router, resource| {
            let gate = Gate {
                verifier: verifier.clone(),
                server: server.clone(),
                resource,
            };
            router.merge(
                Router::new()
                    .route_service(resource.path, service.clone())
                    .route_layer(middleware::from_fn_with_state(gate, authenticate)),
            )
        })
}

async fn authenticate(
    State(gate): State<Gate>,
    headers: HeaderMap,
    mut request: Request,
    next: Next,
) -> Response {
    let host = forwarded_host(&headers);
    let verified = match bearer_token(&headers) {
        Some(token) => gate.verifier.verify(token, host, gate.resource).await,
        None => Err(AuthFailure::Unauthorized),
    };

    match verified {
        Ok(grant) if gate.server.admits(&grant) => {
            request.extensions_mut().insert(grant);
            next.run(request).await
        }
        Ok(_) | Err(AuthFailure::InsufficientScope) => gate.verifier.challenge(
            StatusCode::FORBIDDEN,
            "insufficient_scope",
            host,
            gate.resource,
        ),
        Err(AuthFailure::Unauthorized) => gate.verifier.challenge(
            StatusCode::UNAUTHORIZED,
            "invalid_token",
            host,
            gate.resource,
        ),
        Err(AuthFailure::Unavailable) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}
