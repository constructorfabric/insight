use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, SecondsFormat, Utc};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;

use super::dto::{ConnectorInstance, SecretFieldState};
use super::model::ManagedBy;
use super::reconcile_run::TENANT_LABEL;
use super::store::Stored;
use crate::domain::connector_catalog::{CatalogEntry, ConnectorCatalog};
use crate::domain::connector_health::{ConnectorSummary, InstanceKey, RunResult, SyncStatus};
use crate::domain::connector_schedules::{Instance, Pauses, Tenant};
use crate::domain::connector_status::{Check, Part, Status, status};

const REVISION_LABEL: &str = "insight.cyberfabric.com/secret-revision";

#[derive(Debug)]
pub(crate) struct Facts<'a> {
    pub(crate) health: &'a [ConnectorSummary],
    pub(crate) finished: &'a HashMap<InstanceKey, SyncStatus>,
    pub(crate) results: &'a [RunResult],
    pub(crate) pauses: &'a Pauses,
    pub(crate) runs: &'a [Instance],
    pub(crate) cron_workflows: &'a [ObjectMeta],
    pub(crate) now: DateTime<Utc>,
}

pub(crate) fn rows(
    catalog: &ConnectorCatalog,
    tenant: Tenant,
    stored: Vec<Stored>,
    facts: &Facts<'_>,
) -> Vec<ConnectorInstance> {
    let tenant_id = tenant.to_string();
    let health: Vec<&ConnectorSummary> = facts
        .health
        .iter()
        .filter(|summary| summary.instance.tenant_id == tenant_id)
        .collect();
    let result_of = |stored: &Stored| {
        facts.results.iter().find(|result| {
            result.instance.tenant_id == tenant_id
                && result.revision == stored.revision.as_str()
                && stored
                    .instance
                    .matches(&result.instance.connector, &result.instance.source_id)
        })
    };
    let applied = |stored: &Stored| {
        sync_label(
            facts.cron_workflows,
            tenant,
            &stored.instance,
            REVISION_LABEL,
        ) == Some(stored.revision.as_str())
    };
    let made_by_api = |connector: &str, source_id: &str| {
        facts
            .runs
            .iter()
            .any(|run| run.matches(connector, source_id))
            || Instance::parse(connector, source_id).is_ok_and(|instance| {
                sync_label(facts.cron_workflows, tenant, &instance, ManagedBy::LABEL)
                    == Some(ManagedBy::API_LABEL)
            })
    };
    let status_of = |connector: &str, source_id: &str, check: Check<'_>| {
        let parts = parts(catalog, &tenant_id, connector, source_id, facts.finished);
        status(
            check,
            &facts.pauses.of(connector, source_id),
            &parts,
            facts.now,
        )
    };

    let mut rows: Vec<ConnectorInstance> = stored
        .into_iter()
        .map(|stored| {
            let outcome = result_of(&stored).map(|result| &result.outcome);
            let check = Check::of(outcome, applied(&stored), saved_at(&stored));
            let status = status_of(
                stored.instance.connector(),
                stored.instance.source_id(),
                check,
            );
            secret_row(catalog, stored, status)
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
        .map(|summary| {
            let instance = &summary.instance;
            let status = status_of(&instance.connector, &instance.source_id, Check::Passed);
            operator_row(catalog, summary, status)
        })
        .collect();
    rows.extend(operator_rows);
    rows.sort_by(|left, right| {
        (&left.connector, &left.source_id).cmp(&(&right.connector, &right.source_id))
    });
    rows
}

fn parts<'a>(
    catalog: &'a ConnectorCatalog,
    tenant_id: &str,
    connector: &'a str,
    source_id: &str,
    finished: &HashMap<InstanceKey, SyncStatus>,
) -> Vec<Part<'a>> {
    let entry = catalog.entry(connector);
    let main = (
        connector,
        entry.map_or(connector, |entry| entry.title.as_str()),
    );
    // shortcut: the catalog has no title for a bundled connector, so its name stands in. Serve its title from the catalog when the admin needs it.
    let bundled = entry
        .into_iter()
        .flat_map(|entry| &entry.bundled_connectors)
        .map(|name| (name.as_str(), name.as_str()));
    std::iter::once(main)
        .chain(bundled)
        .map(|(name, title)| Part {
            title,
            last_finished: finished
                .get(&InstanceKey {
                    connector: name.to_owned(),
                    tenant_id: tenant_id.to_owned(),
                    source_id: source_id.to_owned(),
                })
                .copied(),
        })
        .collect()
}

fn saved_at(stored: &Stored) -> DateTime<Utc> {
    // INVARIANT: Kubernetes always sets creationTimestamp, so the fallback never shows a check as running without end.
    stored
        .updated_at
        .or(stored.created_at)
        .unwrap_or(DateTime::UNIX_EPOCH)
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

pub(crate) fn written(
    catalog: &ConnectorCatalog,
    stored: Stored,
    now: DateTime<Utc>,
) -> ConnectorInstance {
    let check = Check::Waiting {
        saved_at: saved_at(&stored),
    };
    secret_row(catalog, stored, status(check, &[], &[], now))
}

fn secret_row(catalog: &ConnectorCatalog, stored: Stored, status: Status) -> ConnectorInstance {
    let entry = catalog.entry(stored.instance.connector());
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
        status,
        created_by: stored.created_by,
        created_at: stored.created_at.map(stamp),
        updated_by: stored.updated_by,
        updated_at: stored.updated_at.map(stamp),
    }
}

pub(super) fn read_only(managed_by: ManagedBy, entry: Option<&CatalogEntry>) -> bool {
    managed_by == ManagedBy::Operator || !entry.is_some_and(|entry| entry.ui_supported)
}

fn operator_row(
    catalog: &ConnectorCatalog,
    summary: &ConnectorSummary,
    status: Status,
) -> ConnectorInstance {
    let instance = &summary.instance;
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
        status,
        created_by: None,
        created_at: None,
        updated_by: None,
        updated_at: None,
    }
}

fn stamp(moment: DateTime<Utc>) -> String {
    moment.to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests;
