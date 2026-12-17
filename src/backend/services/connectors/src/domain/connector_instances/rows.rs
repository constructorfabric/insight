use std::collections::BTreeMap;

use chrono::{DateTime, SecondsFormat, Utc};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;

use super::dto::{ConnectorInstance, InstanceState, SecretFieldState};
use super::model::{ManagedBy, State};
use super::reason::Reason;
use super::reconcile_run::TENANT_LABEL;
use super::store::Stored;
use crate::domain::connector_catalog::{CatalogEntry, ConnectorCatalog};
use crate::domain::connector_health::{ConnectorSummary, RunOutcome, RunResult, SyncStatus};
use crate::domain::connector_schedules::{Instance, Tenant};

const REVISION_LABEL: &str = "insight.cyberfabric.com/secret-revision";

pub(crate) fn rows(
    catalog: &ConnectorCatalog,
    tenant: Tenant,
    stored: Vec<Stored>,
    health: &[ConnectorSummary],
    results: &[RunResult],
    runs: &[Instance],
    cron_workflows: &[ObjectMeta],
) -> Vec<ConnectorInstance> {
    let tenant_id = tenant.to_string();
    let health: Vec<&ConnectorSummary> = health
        .iter()
        .filter(|summary| summary.instance.tenant_id == tenant_id)
        .collect();
    let summary_of = |connector: &str, source_id: &str| {
        health.iter().copied().find(|summary| {
            summary.instance.connector == connector && summary.instance.source_id == source_id
        })
    };
    let result_of = |stored: &Stored| {
        results.iter().find(|result| {
            result.instance.tenant_id == tenant_id
                && result.revision == stored.revision.as_str()
                && stored
                    .instance
                    .matches(&result.instance.connector, &result.instance.source_id)
        })
    };
    let applied = |stored: &Stored| {
        sync_label(cron_workflows, tenant, &stored.instance, REVISION_LABEL)
            == Some(stored.revision.as_str())
    };
    let made_by_api = |connector: &str, source_id: &str| {
        runs.iter().any(|run| run.matches(connector, source_id))
            || Instance::parse(connector, source_id).is_ok_and(|instance| {
                sync_label(cron_workflows, tenant, &instance, ManagedBy::LABEL)
                    == Some(ManagedBy::API_LABEL)
            })
    };

    let mut rows: Vec<ConnectorInstance> = stored
        .into_iter()
        .map(|stored| {
            let summary = summary_of(stored.instance.connector(), stored.instance.source_id());
            let state = saved_state(result_of(&stored), applied(&stored), summary);
            secret_row(catalog, stored, state)
        })
        .collect();
    let operator_rows: Vec<ConnectorInstance> = health
        .iter()
        .filter(|summary| {
            summary.configured && catalog.main_of(&summary.instance.connector).is_none()
        })
        .filter(|summary| {
            !rows.iter().any(|row| {
                row.connector == summary.instance.connector
                    && row.source_id == summary.instance.source_id
            })
        })
        .filter(|summary| !made_by_api(&summary.instance.connector, &summary.instance.source_id))
        .map(|summary| operator_row(catalog, summary))
        .collect();
    rows.extend(operator_rows);
    rows.sort_by(|left, right| {
        (&left.connector, &left.source_id).cmp(&(&right.connector, &right.source_id))
    });
    rows
}

fn sync_label<'a>(
    cron_workflows: &'a [ObjectMeta],
    tenant: Tenant,
    instance: &Instance,
    key: &str,
) -> Option<&'a str> {
    let name = instance.workflow_name(tenant).ok()?;
    let labels = cron_workflows
        .iter()
        .find(|meta| meta.name.as_deref() == Some(name.as_str()))?
        .labels
        .as_ref()?;
    if labels.get(TENANT_LABEL) != Some(&tenant.to_string()) {
        return None;
    }
    labels.get(key).map(String::as_str)
}

pub(crate) fn pending(catalog: &ConnectorCatalog, stored: Stored) -> ConnectorInstance {
    secret_row(catalog, stored, State::Pending)
}

fn secret_row(catalog: &ConnectorCatalog, stored: Stored, state: State) -> ConnectorInstance {
    let entry = catalog.entry(stored.instance.connector());
    let (state, reason) = dto_state(state);
    let read_only = read_only(stored.managed_by, entry);
    ConnectorInstance {
        connector: stored.instance.connector().to_owned(),
        source_id: stored.instance.source_id().to_owned(),
        display_name: stored.display_name,
        managed_by: stored.managed_by,
        read_only,
        revision: (!read_only).then(|| stored.revision.as_str().to_owned()),
        fields: entry
            .map(|entry| stored.data.plain_fields(entry))
            .unwrap_or_default(),
        secret_fields: entry
            .map(|entry| stored.data.secret_fields(entry))
            .unwrap_or_default()
            .into_iter()
            .map(|(key, set)| (key, SecretFieldState { set }))
            .collect(),
        bundled: entry
            .map(|entry| entry.bundled_connectors.clone())
            .unwrap_or_default(),
        state,
        reason,
        created_by: stored.created_by,
        created_at: stored.created_at.map(stamp),
        updated_by: stored.updated_by,
        updated_at: stored.updated_at.map(stamp),
    }
}

pub(super) fn read_only(managed_by: ManagedBy, entry: Option<&CatalogEntry>) -> bool {
    managed_by == ManagedBy::Operator || !entry.is_some_and(|entry| entry.ui_supported)
}

fn operator_row(catalog: &ConnectorCatalog, summary: &ConnectorSummary) -> ConnectorInstance {
    let instance = &summary.instance;
    let (state, reason) = dto_state(sync_state(summary));
    ConnectorInstance {
        connector: instance.connector.clone(),
        source_id: instance.source_id.clone(),
        display_name: instance.source_id.clone(),
        managed_by: ManagedBy::Operator,
        read_only: true,
        revision: None,
        fields: BTreeMap::new(),
        secret_fields: BTreeMap::new(),
        bundled: catalog
            .entry(&instance.connector)
            .map(|entry| entry.bundled_connectors.clone())
            .unwrap_or_default(),
        state,
        reason,
        created_by: None,
        created_at: None,
        updated_by: None,
        updated_at: None,
    }
}

fn saved_state(
    result: Option<&RunResult>,
    applied: bool,
    summary: Option<&ConnectorSummary>,
) -> State {
    match result.map(|result| &result.outcome) {
        Some(RunOutcome::CheckFailed { reason }) => State::Failing(Reason::reported(reason)),
        None if !applied => State::Pending,
        Some(RunOutcome::Configured) | None => summary.map_or(State::Configured, sync_state),
    }
}

fn sync_state(summary: &ConnectorSummary) -> State {
    summary
        .last_sync
        .as_ref()
        .and_then(|sync| failure(sync.status))
        .map_or(State::Configured, |sentence| {
            State::Failing(Reason::fixed(sentence))
        })
}

fn failure(status: SyncStatus) -> Option<&'static str> {
    match status {
        SyncStatus::Failed => Some("The last sync failed."),
        SyncStatus::Incomplete => Some("The last sync did not finish."),
        SyncStatus::Pending
        | SyncStatus::Running
        | SyncStatus::Succeeded
        | SyncStatus::Cancelled
        | SyncStatus::Unknown => None,
    }
}

fn dto_state(state: State) -> (InstanceState, Option<String>) {
    match state {
        State::Pending => (InstanceState::Pending, None),
        State::Configured => (InstanceState::Configured, None),
        State::Failing(reason) => (InstanceState::Failing, Some(reason.as_str().to_owned())),
    }
}

fn stamp(moment: DateTime<Utc>) -> String {
    moment.to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests;
