use std::collections::BTreeMap;

use chrono::{DateTime, SecondsFormat, Utc};
use kube::api::DynamicObject;

use super::dto::{ConnectorInstance, InstanceState, SecretFieldState};
use super::model::{ManagedBy, State};
use super::reason::Reason;
use super::reconcile_run::TENANT_LABEL;
use super::store::Stored;
use crate::domain::connector_catalog::ConnectorCatalog;
use crate::domain::connector_health::{ConnectorSummary, RunOutcome, RunResult, SyncStatus};
use crate::domain::connector_schedules::{Instance, Tenant};

const REVISION_LABEL: &str = "insight.cyberfabric.com/secret-revision";

pub(crate) fn rows(
    catalog: &ConnectorCatalog,
    tenant: Tenant,
    stored: Vec<Stored>,
    health: &[ConnectorSummary],
    results: &[RunResult],
    made_by_api: &[Instance],
    cron_workflows: &[DynamicObject],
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
        let Ok(name) = stored.instance.workflow_name(tenant) else {
            return false;
        };
        cron_workflows.iter().any(|object| {
            let label = |key| {
                object
                    .metadata
                    .labels
                    .as_ref()?
                    .get(key)
                    .map(String::as_str)
            };
            object.metadata.name.as_deref() == Some(name.as_str())
                && label(TENANT_LABEL) == Some(tenant_id.as_str())
                && label(REVISION_LABEL) == Some(stored.revision.as_str())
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
        .filter(|summary| {
            !made_by_api
                .iter()
                .any(|run| run.matches(&summary.instance.connector, &summary.instance.source_id))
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
    secret_row(catalog, stored, State::Pending)
}

fn secret_row(catalog: &ConnectorCatalog, stored: Stored, state: State) -> ConnectorInstance {
    let entry = catalog.entry(stored.instance.connector());
    let (state, reason) = dto_state(state);
    let read_only = stored.managed_by == ManagedBy::Operator;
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

fn operator_row(catalog: &ConnectorCatalog, summary: &ConnectorSummary) -> ConnectorInstance {
    let instance = &summary.instance;
    let (state, reason) = dto_state(sync_state(summary, None));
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
    let checked_at = match result.map(|result| (&result.outcome, result.at)) {
        Some((RunOutcome::CheckFailed { reason }, _)) => {
            return State::Failing(Reason::reported(reason));
        }
        Some((RunOutcome::Configured, at)) => Some(at),
        None if applied => None,
        None => return State::Pending,
    };
    summary.map_or(State::Configured, |summary| sync_state(summary, checked_at))
}

fn sync_state(summary: &ConnectorSummary, after: Option<DateTime<Utc>>) -> State {
    let Some(sync) = summary.last_sync.as_ref() else {
        return State::Configured;
    };
    let ended_after = after.is_none_or(|after| sync.job_updated_at.is_some_and(|at| at > after));
    failure(sync.status)
        .filter(|_| ended_after)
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
