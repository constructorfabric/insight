use std::collections::BTreeMap;

use chrono::{DateTime, SecondsFormat, Utc};

use super::dto::{ConnectorInstance, InstanceState, SecretFieldState};
use super::model::{ManagedBy, State};
use super::reason::Reason;
use super::store::Stored;
use crate::domain::connector_catalog::ConnectorCatalog;
use crate::domain::connector_health::{ConnectorSummary, RunOutcome, RunResult, SyncStatus};
use crate::domain::connector_schedules::{Instance, Tenant};

pub(crate) fn rows(
    catalog: &ConnectorCatalog,
    tenant: Tenant,
    stored: Vec<Stored>,
    health: &[ConnectorSummary],
    results: &[RunResult],
    api_runs: &[Instance],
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
    let result_of = |stored: &Stored| {
        results.iter().find(|result| {
            result.instance.tenant_id == tenant
                && result.revision == stored.revision.as_str()
                && stored
                    .instance
                    .matches(&result.instance.connector, &result.instance.source_id)
        })
    };

    let mut rows: Vec<ConnectorInstance> = stored
        .into_iter()
        .map(|stored| {
            let summary = summary_of(stored.instance.connector(), stored.instance.source_id());
            let state = saved_state(result_of(&stored), summary);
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
        // INVARIANT: the service starts a run only for an instance that it manages, so a run
        // without a Secret marks an instance that the API deleted.
        .filter(|summary| {
            !api_runs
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

fn saved_state(result: Option<&RunResult>, summary: Option<&ConnectorSummary>) -> State {
    let Some(result) = result else {
        return State::Pending;
    };
    match (&result.outcome, summary) {
        (RunOutcome::CheckFailed { reason }, _) => State::Failing(Reason::reported(reason)),
        (RunOutcome::Configured, Some(summary)) => sync_state(summary, Some(result.at)),
        (RunOutcome::Configured, None) => State::Configured,
    }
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
