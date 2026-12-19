use std::collections::BTreeMap;

use chrono::{DateTime, SecondsFormat, Utc};

use super::dto::{ConnectorInstance, InstanceState, SecretFieldState};
use super::model::{ManagedBy, State};
use super::reason::Reason;
use super::store::Stored;
use crate::domain::connector_catalog::{CatalogEntry, ConnectorCatalog};
use crate::domain::connector_health::{Attention, ConnectorSummary, SyncStatus};
use crate::domain::connector_schedules::Tenant;

pub(crate) fn rows(
    catalog: &ConnectorCatalog,
    tenant: Tenant,
    stored: Vec<Stored>,
    health: &[ConnectorSummary],
) -> Vec<ConnectorInstance> {
    let tenant = tenant.to_string();
    let health: Vec<&ConnectorSummary> = health
        .iter()
        .filter(|summary| summary.instance.tenant_id == tenant)
        .collect();
    let summary_of = |connector: &str, source_id: &str| {
        health.iter().copied().find(|summary| {
            summary.instance.connector == connector && summary.instance.source_id == source_id
        })
    };

    let mut rows: Vec<ConnectorInstance> = stored
        .into_iter()
        .map(|stored| {
            let summary = summary_of(stored.instance.connector(), stored.instance.source_id());
            secret_row(catalog, stored, summary)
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
        .map(|summary| operator_row(catalog, summary))
        .collect();
    rows.extend(operator_rows);
    rows.sort_by(|left, right| {
        (&left.connector, &left.source_id).cmp(&(&right.connector, &right.source_id))
    });
    rows
}

pub(crate) fn pending(catalog: &ConnectorCatalog, stored: Stored) -> ConnectorInstance {
    secret_row(catalog, stored, None)
}

fn secret_row(
    catalog: &ConnectorCatalog,
    stored: Stored,
    summary: Option<&ConnectorSummary>,
) -> ConnectorInstance {
    let entry = catalog.entry(stored.instance.connector());
    let (state, reason) = dto_state(state(summary));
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
    let (state, reason) = dto_state(state(Some(summary)));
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

fn state(summary: Option<&ConnectorSummary>) -> State {
    let Some(summary) = summary.filter(|summary| summary.configured) else {
        return State::Pending;
    };
    match summary.attention() {
        Attention::Failing => State::Failing(Reason::fixed(failure(summary))),
        Attention::Unreadable
        | Attention::Settled
        | Attention::NeverRan
        | Attention::NoLongerConfigured => State::Configured,
    }
}

fn failure(summary: &ConnectorSummary) -> &'static str {
    match summary.last_sync.as_ref().map(|sync| sync.status) {
        Some(SyncStatus::Incomplete) => "The last sync did not finish.",
        Some(
            SyncStatus::Failed
            | SyncStatus::Pending
            | SyncStatus::Running
            | SyncStatus::Succeeded
            | SyncStatus::Cancelled
            | SyncStatus::Unknown,
        )
        | None => "The last sync failed.",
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
