use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::api::AppState;

// The sweep only cleans up: each request of a suspended tenant is refused and its
// session revoked anyway, so a slow Redis never delays the start.
const SWEEP_LIMIT: Duration = Duration::from_secs(60);

/// Runs [`revoke_suspended`] once in the background, bounded by [`SWEEP_LIMIT`].
pub(crate) fn spawn(state: Arc<AppState>, cancel: CancellationToken) {
    if state.cfg.idp.suspended_tenants().is_empty() {
        return;
    }
    tokio::spawn(async move {
        tokio::select! {
            () = cancel.cancelled() => {}
            swept = tokio::time::timeout(SWEEP_LIMIT, revoke_suspended(&state)) => match swept {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::error!(
                    error = format!("{error:#}"),
                    "Could not revoke the sessions of a suspended tenant. Requests of the tenant are refused anyway."
                ),
                Err(_) => tracing::warn!(
                    limit_seconds = SWEEP_LIMIT.as_secs(),
                    "The revocation of suspended tenants passed its time limit. Requests of the tenant are refused anyway."
                ),
            },
        }
    });
}

/// Revokes the sessions and MCP refresh grants of each suspended tenant (#4390).
/// The checks on each request refuse them anyway; this removes them at boot.
pub(crate) async fn revoke_suspended(state: &AppState) -> anyhow::Result<()> {
    for tenant in state.cfg.idp.suspended_tenants() {
        let sessions = state
            .sessions
            .revoke_tenant_sessions(&tenant.to_string())
            .await?;
        let grants = state.mcp_oauth.delete_tenant_refresh_grants(tenant).await?;
        tracing::warn!(
            target: "audit",
            event = "tenant_suspended_revoked",
            tenant_id = %tenant,
            sessions,
            mcp_grants = grants,
            "The tenant is suspended: its sessions and MCP refresh grants are revoked."
        );
    }
    Ok(())
}
