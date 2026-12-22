use std::net::SocketAddr;
use std::sync::Arc;

use authn_resolver_sdk::AuthNResolverClient;
use axum::Router;
use secrecy::ExposeSecret as _;
use tokio_util::sync::CancellationToken;

use insight_mcp::ToolSet;

use crate::config::{McpConfig, SqlApiConfig};

mod api;
pub(crate) mod executor;

#[cfg(test)]
mod tests;

pub(crate) fn validate_config(mcp: &McpConfig, api: &SqlApiConfig) -> anyhow::Result<()> {
    if !mcp.enabled && !api.enabled {
        return Ok(());
    }
    mcp.bind_addr.parse::<SocketAddr>()?;
    if mcp.enabled {
        insight_mcp::validate_public_url(&mcp.public_url, mcp.allow_insecure_private_network)?;
    }
    if !runs_sql(mcp, api) {
        return Ok(());
    }
    anyhow::ensure!(
        mcp.max_concurrent_queries > 0,
        "SQL explorer concurrency must be positive"
    );
    anyhow::ensure!(
        !mcp.clickhouse_user.trim().is_empty(),
        "SQL explorer ClickHouse user is empty"
    );
    anyhow::ensure!(
        !mcp.clickhouse_password.expose_secret().is_empty(),
        "SQL explorer ClickHouse password is empty"
    );
    Ok(())
}

fn runs_sql(mcp: &McpConfig, api: &SqlApiConfig) -> bool {
    (mcp.enabled && mcp.query_sql_enabled) || api.enabled
}

/// The listener of the SQL API and of the one MCP server. `v3_tools` joins
/// `query_sql` on the MCP server when the v3 gear runs in this process.
pub(crate) async fn start(
    mcp: &McpConfig,
    api: &SqlApiConfig,
    authn: Arc<dyn AuthNResolverClient>,
    v3_tools: Option<Arc<dyn ToolSet>>,
    clickhouse_url: &str,
    clickhouse_database: &str,
    cancellation: CancellationToken,
) -> anyhow::Result<()> {
    validate_config(mcp, api)?;
    if !mcp.enabled && !api.enabled {
        return Ok(());
    }
    let executor = runs_sql(mcp, api).then(|| {
        let client = insight_clickhouse::Client::new(
            insight_clickhouse::Config::new(clickhouse_url, clickhouse_database)
                .with_auth(
                    &mcp.clickhouse_user,
                    mcp.clickhouse_password.expose_secret(),
                )
                .without_query_bounds(),
        );
        executor::QueryExecutor::new(client, mcp.max_concurrent_queries)
    });
    let mut router = Router::new();
    if mcp.enabled {
        let mut sets: Vec<Arc<dyn ToolSet>> = Vec::new();
        if mcp.query_sql_enabled
            && let Some(executor) = &executor
        {
            sets.push(Arc::new(crate::mcp::SqlExplorer::new(executor.clone())));
        }
        sets.extend(v3_tools);
        router = router.merge(crate::mcp::router(mcp, sets, &cancellation)?);
    }
    if api.enabled
        && let Some(executor) = executor
    {
        router = router.merge(api::router(authn, executor));
    }
    let listener = tokio::net::TcpListener::bind(&mcp.bind_addr).await?;
    tracing::info!(bind_addr = %mcp.bind_addr, "SQL explorer listening");
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, router)
            .with_graceful_shutdown(cancellation.cancelled_owned())
            .await
        {
            tracing::error!(%error, "SQL explorer stopped unexpectedly");
        }
    });
    Ok(())
}
