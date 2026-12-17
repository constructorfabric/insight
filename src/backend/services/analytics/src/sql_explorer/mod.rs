use std::net::SocketAddr;
use std::sync::Arc;

use authn_resolver_sdk::AuthNResolverClient;
use axum::Router;
use secrecy::ExposeSecret as _;
use tokio_util::sync::CancellationToken;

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
        crate::mcp::validate_public_url(&mcp.public_url, mcp.allow_insecure_private_network)?;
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

pub(crate) async fn start(
    mcp: &McpConfig,
    api: &SqlApiConfig,
    authn: Arc<dyn AuthNResolverClient>,
    clickhouse_url: &str,
    clickhouse_database: &str,
    cancellation: CancellationToken,
) -> anyhow::Result<()> {
    validate_config(mcp, api)?;
    if !mcp.enabled && !api.enabled {
        return Ok(());
    }
    let client = insight_clickhouse::Client::new(
        insight_clickhouse::Config::new(clickhouse_url, clickhouse_database)
            .with_auth(
                &mcp.clickhouse_user,
                mcp.clickhouse_password.expose_secret(),
            )
            .without_query_bounds(),
    );
    let executor = executor::QueryExecutor::new(client, mcp.max_concurrent_queries);
    let mut router = Router::new();
    if mcp.enabled {
        router = router.merge(crate::mcp::router(
            mcp,
            executor.clone(),
            cancellation.child_token(),
        )?);
    }
    if api.enabled {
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
