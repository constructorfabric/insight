use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Extension, Path, Query};
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use chrono::Utc;
use serde::Deserialize;
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;

use super::connector_instances::{Store, instance_rows};
use super::error::ConnectorHealthError;
use super::{ADMIN_ONLY, AppState, require_admin};
use crate::domain::connector_catalog::ConnectorCatalog;
use crate::domain::connector_health::{
    ConnectorHealth, ConnectorHealthResponse, ConnectorName, HISTORY_WINDOW, LedgerFacts, SourceId,
    SyncHistoryResponse, read_health, read_syncs,
};
use crate::domain::connector_schedules::Tenant;
use crate::domain::connector_status::Status;

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct SyncScopeQuery {
    pub source_id: Option<String>,
}

pub async fn get_connector_health(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(catalog): Extension<Arc<ConnectorCatalog>>,
    Extension(store): Extension<Store>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, CanonicalError> {
    require_admin(&state, &headers, admin_only).await?;
    let tenant = caller_tenant(&ctx)?;
    let scoped = state.ch.scoped(&ctx).map_err(read_error)?;

    let (facts, ledger_error) = match read_health(scoped).await {
        Ok(facts) => (facts, None),
        Err(error) if state.cluster.client.is_some() => (LedgerFacts::default(), Some(error)),
        Err(error) => return Err(read_error(error)),
    };

    let mut response = ConnectorHealthResponse::from_facts(facts, Utc::now());
    if let Err(error) = crate::domain::connector_health::schedules::enrich(
        &state.db,
        &state.cluster,
        tenant,
        &mut response,
    )
    .await
    {
        tracing::error!(error = %error, "connector health schedule read failed");
        response.schedule_read_error =
            Some("Current sync job schedules could not be read.".to_owned());
        for row in &mut response.connectors {
            row.schedule = None;
            row.schedule_request = None;
        }
    }

    if state.cluster.client.is_some() {
        response.sync_actions_available = true;
        enrich_history(&state.db, &state.cluster.namespace, tenant, &mut response).await;
    }
    if let Some(error) = ledger_error {
        if response.connectors.is_empty() {
            return Err(read_error(error));
        }
        tracing::warn!(%error,"connector inventory unavailable; serving durable run history");
        response.schedule_read_error =
            Some("Current connector configuration and schedules could not be read.".into());
    }
    if let Some(rows) = instance_rows(&state, &catalog, store.as_deref(), &ctx).await {
        let statuses = rows
            .iter()
            .map(|row| {
                (
                    (row.connector.as_str(), row.source_id.as_str()),
                    &row.status,
                )
            })
            .collect();
        attach_statuses(&mut response.connectors, &statuses, &catalog);
    }
    Ok(Json(response))
}

/// A bundled connector has no instance of its own, so its row shows the status of its main instance.
fn attach_statuses(
    connectors: &mut [ConnectorHealth],
    statuses: &HashMap<(&str, &str), &Status>,
    catalog: &ConnectorCatalog,
) {
    for row in connectors {
        let main = catalog
            .main_of(&row.connector)
            .map_or(row.connector.as_str(), |entry| entry.name.as_str());
        row.status = row
            .source_id
            .as_deref()
            .and_then(|source_id| statuses.get(&(main, source_id)))
            .map(|&status| status.clone());
    }
}

pub async fn get_connector_syncs(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    headers: HeaderMap,
    Path(connector): Path<String>,
    Query(scope): Query<SyncScopeQuery>,
) -> Result<impl IntoResponse, CanonicalError> {
    require_admin(&state, &headers, admin_only).await?;
    let tenant = caller_tenant(&ctx)?;
    let scoped = state.ch.scoped(&ctx).map_err(read_error)?;

    let name = ConnectorName::parse(&connector).ok_or_else(unnamed_connector)?;
    let source = parse_source(&scope)?;
    let syncs = read_syncs(scoped, name.as_str(), source.as_ref()).await;

    let source_id = source.map(SourceId::into_string);
    let (runs, history_read_error) = if state.cluster.client.is_some() {
        match crate::domain::run_history::history::runs(
            &state.db,
            &state.cluster.namespace,
            name.as_str(),
            tenant,
            source_id.as_deref(),
        )
        .await
        {
            Ok(runs) => (runs, None),
            Err(error) => (Vec::new(), Some(history_note(&error))),
        }
    } else {
        (Vec::new(), None)
    };
    let syncs = match syncs {
        Ok(syncs) => syncs,
        Err(error) if !runs.is_empty() => {
            tracing::warn!(%error,"legacy sync history unavailable");
            Vec::new()
        }
        Err(error) => return Err(read_error(error)),
    };
    let mut result = SyncHistoryResponse::build(
        name.into_string(),
        tenant.to_string(),
        source_id,
        syncs,
        HISTORY_WINDOW,
    );
    result.runs = runs;
    result.history_read_error = history_read_error;
    Ok(Json(result))
}

async fn enrich_history(
    db: &sea_orm::DatabaseConnection,
    namespace: &str,
    tenant: Tenant,
    response: &mut ConnectorHealthResponse,
) {
    if let Err(error) =
        crate::domain::run_history::history::enrich(db, namespace, tenant, response).await
    {
        response.history_read_error = Some(history_note(&error));
    }
}

fn history_note(error: &sea_orm::DbErr) -> String {
    tracing::error!(%error, "Sync run history read did not complete.");
    "Sync run history is unavailable.".into()
}

fn caller_tenant(ctx: &SecurityContext) -> Result<Tenant, CanonicalError> {
    Tenant::parse(ctx.subject_tenant_id()).ok_or_else(|| {
        ConnectorHealthError::permission_denied()
            .with_reason("the caller has no tenant")
            .create()
    })
}

fn parse_source(scope: &SyncScopeQuery) -> Result<Option<SourceId>, CanonicalError> {
    scope
        .source_id
        .as_deref()
        .map(|source| SourceId::parse(source).ok_or_else(unnamed_source))
        .transpose()
}

fn admin_only() -> CanonicalError {
    ConnectorHealthError::permission_denied()
        .with_reason(ADMIN_ONLY)
        .create()
}

fn unnamed_connector() -> CanonicalError {
    ConnectorHealthError::invalid_argument()
        .with_field_violation(
            "connector",
            "lowercase letters, digits and hyphens only",
            "INVALID",
        )
        .create()
}

fn unnamed_source() -> CanonicalError {
    ConnectorHealthError::invalid_argument()
        .with_field_violation(
            "source_id",
            "lowercase letters, digits and hyphens only",
            "INVALID",
        )
        .create()
}

#[expect(clippy::needless_pass_by_value, reason = "used directly as map_err")]
fn read_error(error: insight_clickhouse::Error) -> CanonicalError {
    if let Some(refusal) = super::error::quota_refusal("connector health read", &error) {
        return refusal;
    }
    tracing::error!(error = %error, "connector health read failed");
    CanonicalError::internal("failed to read connector health").create()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod live_tests;
