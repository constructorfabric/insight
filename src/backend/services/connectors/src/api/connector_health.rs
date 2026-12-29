use std::collections::BTreeMap;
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
    SyncHistoryResponse, order, read_health, read_syncs,
};
use crate::domain::connector_instances::InstanceStatus;
use crate::domain::connector_schedules::Tenant;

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

    let (mut facts, ledger_error) = match read_health(scoped).await {
        Ok(facts) => (facts, None),
        Err(error) if state.cluster.client.is_some() => (LedgerFacts::default(), Some(error)),
        Err(error) => return Err(read_error(error)),
    };

    let listed = if ledger_error.is_none() {
        instance_rows(&state, &catalog, store.as_deref(), &ctx, &facts.summaries)
            .await
            .ok()
    } else {
        None
    };
    let checked_at = facts.sealed_at;
    let removed = std::mem::take(&mut facts.removed);
    let mut response = ConnectorHealthResponse::from_facts(facts, Utc::now());
    if let Some(listed) = listed {
        attach_listed(&mut response.connectors, tenant, listed);
    }
    if let Err(error) = crate::domain::connector_health::schedules::enrich(
        &state.db,
        &state.cluster,
        tenant,
        &mut response,
    )
    .await
    {
        tracing::error!(error = %error, "connector health schedule read failed");
        response.schedule_read_error = Some("The schedules cannot be read now.".to_owned());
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
            Some("The connectors and their schedules cannot be read now.".into());
    }
    response.connectors.retain(|row| !row.is_removed(&removed));
    attach_titles(&mut response.connectors, &catalog);
    response.connectors = order(response.connectors, checked_at, &catalog);
    Ok(Json(response))
}

fn attach_listed(
    connectors: &mut Vec<ConnectorHealth>,
    tenant: Tenant,
    listed: Vec<InstanceStatus>,
) {
    let mut listed: BTreeMap<(String, String), InstanceStatus> = listed
        .into_iter()
        .map(|row| ((row.connector.clone(), row.source_id.clone()), row))
        .collect();

    for row in connectors.iter_mut() {
        let instance = row
            .source_id
            .clone()
            .and_then(|source_id| listed.remove(&(row.connector.clone(), source_id)));
        attach(row, instance);
    }
    connectors.extend(
        listed
            .into_iter()
            .map(|((connector, source_id), instance)| {
                let mut row =
                    ConnectorHealth::unrecorded(connector, tenant.to_string(), Some(source_id));
                attach(&mut row, Some(instance));
                row
            }),
    );
}

fn attach(row: &mut ConnectorHealth, instance: Option<InstanceStatus>) {
    row.configured = instance.is_some();
    if let Some(instance) = instance {
        row.display_name = Some(instance.display_name);
        row.read_only = Some(instance.read_only);
        row.included_with = instance.included_with;
        row.condition = Some(instance.decision.condition);
        row.status = Some(instance.decision.status);
        row.actions = Some(instance.decision.actions);
    }
}

fn attach_titles(connectors: &mut [ConnectorHealth], catalog: &ConnectorCatalog) {
    for row in connectors {
        if let Some(title) = catalog.title_of(&row.connector) {
            title.clone_into(&mut row.title);
        }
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
    "The sync history cannot be read now.".into()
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
