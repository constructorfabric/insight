use std::sync::Arc;

use axum::Router;
use futures::future::BoxFuture;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Tool};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use insight_mcp::{Grant, QUERY_SCOPE, SubjectType, ToolSet};

use crate::config::McpConfig;
use crate::sql_explorer::executor::QueryExecutor;

const INSTRUCTIONS: &str = "Explore the ClickHouse warehouse through query_sql. Start with system.databases, then system.tables and system.columns. Query only bronze_*, staging, silver, identity, config, and the configured gold database. Prefer narrow SELECT lists and LIMIT clauses.";

#[derive(Debug, Deserialize, JsonSchema)]
struct QuerySqlRequest {
    /// One ClickHouse SELECT or WITH statement. Multiple CTEs and nested queries are allowed.
    sql: String,
}

#[derive(Clone)]
pub(crate) struct SqlExplorer {
    executor: QueryExecutor,
    tool_router: ToolRouter<Self>,
}

impl SqlExplorer {
    pub(crate) fn new(executor: QueryExecutor) -> Self {
        Self {
            executor,
            tool_router: Self::tool_router(),
        }
    }

    async fn run_query_sql(&self, sql: String) -> CallToolResult {
        match self
            .executor
            .query(sql, None, |value| Ok(CallToolResult::structured(value)))
            .await
        {
            Ok(result) => result,
            Err(error) => tool_error(error.public_message()),
        }
    }
}

#[tool_router]
impl SqlExplorer {
    #[tool(
        name = "query_sql",
        description = "Run one read-only ClickHouse SELECT/WITH query over bronze_*, staging, silver, gold, identity, and config data. Use system.databases, system.tables, and system.columns to discover schemas. Multiple CTEs, joins, unions, and nested subqueries are allowed; multiple top-level statements, query SETTINGS/FORMAT clauses, and external table functions are rejected."
    )]
    async fn query_sql(
        &self,
        Parameters(QuerySqlRequest { sql }): Parameters<QuerySqlRequest>,
    ) -> CallToolResult {
        self.run_query_sql(sql).await
    }
}

impl ToolSet for SqlExplorer {
    fn admits(&self, grant: &Grant) -> bool {
        grant.is_administrator()
            && grant.holds(QUERY_SCOPE)
            && grant.subject_type() == SubjectType::User
    }

    fn resource(&self) -> insight_mcp::Resource {
        insight_mcp::ANALYTICS
    }

    fn tools(&self) -> Vec<Tool> {
        self.tool_router.list_all()
    }

    fn instructions(&self) -> &'static str {
        INSTRUCTIONS
    }

    fn call(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> BoxFuture<'_, Result<CallToolResponse, ErrorData>> {
        Box::pin(
            self.tool_router
                .call(ToolCallContext::new(self, request, context)),
        )
    }
}

/// The one MCP server of the install, at the path of each tool set it serves.
pub(crate) fn router(
    config: &McpConfig,
    sets: Vec<Arc<dyn ToolSet>>,
    cancellation: &CancellationToken,
) -> anyhow::Result<Router> {
    let verifier = insight_mcp::TokenVerifier::new(
        &config.public_url,
        &config.jwks_url,
        config.allow_insecure_private_network,
    )?;
    let server = insight_mcp::McpServer::new(sets);
    if server.is_empty() {
        tracing::warn!("MCP server has no tool set. It mounts no path");
    }

    Ok(insight_mcp::router(&verifier, &server, cancellation))
}

fn tool_error(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

#[cfg(test)]
mod tests;
