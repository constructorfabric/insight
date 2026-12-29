use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, SecondsFormat, Utc};
use kube::api::DynamicObject;
use serde_json::Value;

use super::dto::{ConnectorInstance, SecretFieldState};
use super::model::ManagedBy;
use super::reconcile_run::TENANT_LABEL;
use super::store::Stored;
use crate::domain::connector_catalog::{CatalogEntry, ConnectorCatalog};
use crate::domain::connector_health::{
    ConnectorSummary, InstanceKey, RunOutcome, RunResult, SyncStatus,
};
use crate::domain::connector_schedules::{Instance, Pauses, Tenant};
use crate::domain::connector_status::{Check, Decision, Job, Part, decide};

const REVISION_LABEL: &str = "insight.cyberfabric.com/secret-revision";

#[derive(Debug)]
pub(crate) struct Facts<'a> {
    pub(crate) health: &'a [ConnectorSummary],
    pub(crate) finished: &'a HashMap<InstanceKey, SyncStatus>,
    pub(crate) results: &'a [RunResult],
    pub(crate) pauses: &'a Pauses,
    pub(crate) runs: &'a [Instance],
    pub(crate) cron_workflows: &'a [DynamicObject],
    pub(crate) now: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InstanceStatus {
    pub(crate) connector: String,
    pub(crate) source_id: String,
    pub(crate) display_name: String,
    pub(crate) read_only: bool,
    pub(crate) included_with: Option<String>,
    pub(crate) decision: Decision,
}

impl Facts<'_> {
    fn settled<'a>(
        &self,
        connector: &str,
        source_id: &str,
        check: Check<'a>,
        saved_at: Option<DateTime<Utc>>,
    ) -> Check<'a> {
        match saved_at {
            Some(saved_at) if self.pauses.only_its_bundle_stops(connector, source_id) => {
                check.and(Check::Waiting { saved_at })
            }
            _ => check,
        }
    }
}

pub(crate) fn rows(
    catalog: &ConnectorCatalog,
    tenant: Tenant,
    stored: Vec<Stored>,
    facts: &Facts<'_>,
) -> Vec<ConnectorInstance> {
    listed(catalog, tenant, stored, facts)
        .into_iter()
        .map(|listed| listed.row)
        .collect()
}

pub(crate) fn statuses(
    catalog: &ConnectorCatalog,
    tenant: Tenant,
    stored: Vec<Stored>,
    facts: &Facts<'_>,
) -> Vec<InstanceStatus> {
    let tenant_id = tenant.to_string();
    let mut statuses = Vec::new();
    for Listed {
        row,
        check,
        saved_at,
    } in listed(catalog, tenant, stored, facts)
    {
        let bundled = catalog
            .entry(&row.connector)
            .into_iter()
            .flat_map(|entry| &entry.bundled_connectors);
        for bundled in bundled {
            let part = Part {
                bundled_title: None,
                last_finished: last_finished(
                    facts.finished,
                    &tenant_id,
                    &bundled.name,
                    &row.source_id,
                ),
            };
            let job = job(facts.cron_workflows, tenant, &bundled.name, &row.source_id);
            let pauses = facts.pauses.of(&bundled.name, &row.source_id);
            let check = facts.settled(&bundled.name, &row.source_id, check, saved_at);
            statuses.push(InstanceStatus {
                connector: bundled.name.clone(),
                source_id: row.source_id.clone(),
                display_name: row.display_name.clone(),
                read_only: row.read_only,
                included_with: Some(row.connector.clone()),
                decision: decide(check, job, &pauses, &[part], facts.now),
            });
        }
        statuses.push(InstanceStatus {
            connector: row.connector,
            source_id: row.source_id,
            display_name: row.display_name,
            read_only: row.read_only,
            included_with: None,
            decision: Decision {
                condition: row.condition,
                status: row.status,
                actions: row.actions,
            },
        });
    }
    statuses
}

#[derive(Debug)]
struct Listed<'a> {
    row: ConnectorInstance,
    check: Check<'a>,
    saved_at: Option<DateTime<Utc>>,
}

fn listed<'a>(
    catalog: &'a ConnectorCatalog,
    tenant: Tenant,
    stored: Vec<Stored>,
    facts: &Facts<'a>,
) -> Vec<Listed<'a>> {
    let tenant_id = tenant.to_string();
    let results: &'a [RunResult] = facts.results;
    let operated = operated(
        catalog,
        tenant,
        &stored,
        facts.health,
        facts.runs,
        facts.cron_workflows,
    );
    let label =
        |instance: &Instance| sync_label(facts.cron_workflows, tenant, instance, REVISION_LABEL);
    let secrets = &stored;
    let check_of = |stored: &Stored| {
        let main = &stored.instance;
        let revision = stored.revision.as_str();
        let saved_at = saved_at(stored);
        let check = Check::of(
            outcome(results, &tenant_id, main, revision),
            label(main) == Some(revision),
            saved_at,
        );
        catalog
            .entry(main.connector())
            .into_iter()
            .flat_map(|entry| &entry.bundled_connectors)
            .filter_map(|part| Some((part, Instance::parse(&part.name, main.source_id()).ok()?)))
            .filter(|(_, instance)| !is_stored(secrets, instance.connector(), instance.source_id()))
            .fold(check, |check, (part, instance)| {
                let result = outcome(results, &tenant_id, &instance, revision);
                check.and(Check::of_part(
                    &part.title,
                    result,
                    label(&instance),
                    revision,
                    saved_at,
                    facts.now,
                ))
            })
    };
    let checks: Vec<Check<'a>> = stored.iter().map(check_of).collect();
    let status_of = |connector: &str, source_id: &str, check: Check<'_>| {
        let parts = parts(catalog, &tenant_id, connector, source_id, facts.finished);
        decide(
            check,
            job(facts.cron_workflows, tenant, connector, source_id),
            &facts.pauses.of(connector, source_id),
            &parts,
            facts.now,
        )
    };

    let mut rows: Vec<Listed<'a>> = stored
        .into_iter()
        .zip(checks)
        .map(|(stored, check)| {
            let connector = stored.instance.connector();
            let source_id = stored.instance.source_id();
            let saved_at = Some(saved_at(&stored));
            let decision = status_of(
                connector,
                source_id,
                facts.settled(connector, source_id, check, saved_at),
            );
            Listed {
                row: secret_row(catalog, stored, decision),
                check,
                saved_at,
            }
        })
        .collect();
    let operator_rows = operated.into_iter().map(|summary| {
        let instance = &summary.instance;
        let decision = status_of(&instance.connector, &instance.source_id, Check::Passed);
        Listed {
            row: operator_row(catalog, summary, decision),
            check: Check::Passed,
            saved_at: None,
        }
    });
    rows.extend(operator_rows);
    let bundled: HashSet<(String, String)> = rows
        .iter()
        .flat_map(|Listed { row, .. }| {
            row.bundled
                .iter()
                .map(|name| (name.clone(), row.source_id.clone()))
        })
        .collect();
    rows.retain(|Listed { row, .. }| {
        !bundled.contains(&(row.connector.clone(), row.source_id.clone()))
    });
    rows.sort_by(|Listed { row: left, .. }, Listed { row: right, .. }| {
        (&left.connector, &left.source_id).cmp(&(&right.connector, &right.source_id))
    });
    rows
}

fn outcome<'a>(
    results: &'a [RunResult],
    tenant_id: &str,
    instance: &Instance,
    revision: &str,
) -> Option<&'a RunOutcome> {
    let result = results.iter().find(|result| {
        result.instance.tenant_id == tenant_id
            && result.revision == revision
            && instance.matches(&result.instance.connector, &result.instance.source_id)
    })?;
    Some(&result.outcome)
}

fn is_stored(stored: &[Stored], connector: &str, source_id: &str) -> bool {
    stored
        .iter()
        .any(|stored| stored.instance.matches(connector, source_id))
}

fn operated<'a>(
    catalog: &ConnectorCatalog,
    tenant: Tenant,
    stored: &[Stored],
    health: &'a [ConnectorSummary],
    runs: &[Instance],
    cron_workflows: &[DynamicObject],
) -> Vec<&'a ConnectorSummary> {
    let tenant_id = tenant.to_string();
    let made_by_api = |connector: &str, source_id: &str| {
        runs.iter().any(|run| run.matches(connector, source_id))
            || Instance::parse(connector, source_id).is_ok_and(|instance| {
                sync_label(cron_workflows, tenant, &instance, ManagedBy::LABEL)
                    == Some(ManagedBy::API_LABEL)
            })
    };
    let configured = |connector: &str, source_id: &str| {
        health.iter().any(|summary| {
            summary.configured
                && summary.instance.tenant_id == tenant_id
                && summary.instance.connector == connector
                && summary.instance.source_id == source_id
        })
    };
    let has_sync_job = |instance: &InstanceKey| {
        Instance::parse(&instance.connector, &instance.source_id)
            .is_ok_and(|instance| sync_job(cron_workflows, tenant, &instance).is_some())
    };
    let comes_with_main = |instance: &InstanceKey| {
        catalog.main_of(&instance.connector).is_some_and(|main| {
            is_stored(stored, &main.name, &instance.source_id)
                || if made_by_api(&main.name, &instance.source_id) {
                    !has_sync_job(instance)
                } else {
                    configured(&main.name, &instance.source_id)
                }
        })
    };
    health
        .iter()
        .filter(|summary| summary.instance.tenant_id == tenant_id)
        .filter(|summary| summary.configured && !comes_with_main(&summary.instance))
        .filter(|summary| {
            !is_stored(
                stored,
                &summary.instance.connector,
                &summary.instance.source_id,
            )
        })
        .filter(|summary| !made_by_api(&summary.instance.connector, &summary.instance.source_id))
        .collect()
}

pub(crate) fn sync_parts<'a>(
    catalog: &'a ConnectorCatalog,
    tenant: Tenant,
    stored: &'a [Stored],
    health: &'a [ConnectorSummary],
    runs: &[Instance],
    cron_workflows: &[DynamicObject],
) -> Vec<(&'a str, &'a str)> {
    let operated = operated(catalog, tenant, stored, health, runs, cron_workflows)
        .into_iter()
        .map(|summary| {
            (
                summary.instance.connector.as_str(),
                summary.instance.source_id.as_str(),
            )
        });
    stored
        .iter()
        .map(|stored| (stored.instance.connector(), stored.instance.source_id()))
        .chain(operated)
        .flat_map(|(connector, source_id)| {
            let bundled = catalog
                .entry(connector)
                .into_iter()
                .flat_map(|entry| &entry.bundled_connectors)
                .map(|bundled| bundled.name.as_str());
            std::iter::once(connector)
                .chain(bundled)
                .map(move |name| (name, source_id))
        })
        .collect()
}

pub(crate) fn main_instance(catalog: &ConnectorCatalog, instance: &Instance) -> Instance {
    catalog
        .main_of(instance.connector())
        .and_then(|main| Instance::parse(&main.name, instance.source_id()).ok())
        .unwrap_or_else(|| instance.clone())
}

pub(crate) fn members(catalog: &ConnectorCatalog, main: &Instance) -> Vec<Instance> {
    let bundled = catalog
        .entry(main.connector())
        .into_iter()
        .flat_map(|entry| &entry.bundled_connectors)
        .filter_map(|bundled| Instance::parse(&bundled.name, main.source_id()).ok());
    std::iter::once(main.clone()).chain(bundled).collect()
}

pub(crate) fn parts_without_a_pass<'a>(
    tenant: Tenant,
    main: &Instance,
    members: &'a [Instance],
    stored: &[Stored],
    results: &[RunResult],
) -> Vec<&'a Instance> {
    let tenant_id = tenant.to_string();
    let Some(secret) = stored
        .iter()
        .find(|stored| stored.instance.matches(main.connector(), main.source_id()))
    else {
        return Vec::new();
    };
    let passed = |part: &Instance| {
        matches!(
            outcome(results, &tenant_id, part, secret.revision.as_str()),
            Some(RunOutcome::Configured)
        )
    };
    members
        .iter()
        .filter(|part| !part.matches(main.connector(), main.source_id()) && !passed(part))
        .collect()
}

fn parts<'a>(
    catalog: &'a ConnectorCatalog,
    tenant_id: &str,
    connector: &'a str,
    source_id: &str,
    finished: &HashMap<InstanceKey, SyncStatus>,
) -> Vec<Part<'a>> {
    let bundled = catalog
        .entry(connector)
        .into_iter()
        .flat_map(|entry| &entry.bundled_connectors)
        .map(|bundled| (bundled.name.as_str(), Some(bundled.title.as_str())));
    std::iter::once((connector, None))
        .chain(bundled)
        .map(|(name, bundled_title)| Part {
            bundled_title,
            last_finished: last_finished(finished, tenant_id, name, source_id),
        })
        .collect()
}

fn last_finished(
    finished: &HashMap<InstanceKey, SyncStatus>,
    tenant_id: &str,
    connector: &str,
    source_id: &str,
) -> Option<SyncStatus> {
    finished
        .get(&InstanceKey {
            connector: connector.to_owned(),
            tenant_id: tenant_id.to_owned(),
            source_id: source_id.to_owned(),
        })
        .copied()
}

fn saved_at(stored: &Stored) -> DateTime<Utc> {
    // INVARIANT: Kubernetes sets creationTimestamp on every Secret, so the epoch is never used.
    stored
        .updated_at
        .or(stored.created_at)
        .unwrap_or(DateTime::UNIX_EPOCH)
}

fn job(cron_workflows: &[DynamicObject], tenant: Tenant, connector: &str, source_id: &str) -> Job {
    let found = Instance::parse(connector, source_id)
        .ok()
        .and_then(|instance| sync_job(cron_workflows, tenant, &instance));
    let Some(object) = found else {
        return Job::Missing;
    };
    let suspended = object
        .data
        .pointer("/spec/suspend")
        .and_then(Value::as_bool);
    Job::Scheduled {
        suspended: suspended == Some(true),
    }
}

fn sync_label<'a>(
    cron_workflows: &'a [DynamicObject],
    tenant: Tenant,
    instance: &Instance,
    key: &str,
) -> Option<&'a str> {
    let labels = sync_job(cron_workflows, tenant, instance)?
        .metadata
        .labels
        .as_ref()?;
    labels.get(key).map(String::as_str)
}

fn sync_job<'a>(
    cron_workflows: &'a [DynamicObject],
    tenant: Tenant,
    instance: &Instance,
) -> Option<&'a DynamicObject> {
    let name = instance.workflow_name(tenant).ok()?;
    let object = cron_workflows
        .iter()
        .find(|object| object.metadata.name.as_deref() == Some(name.as_str()))?;
    let labels = object.metadata.labels.as_ref()?;
    (labels.get(TENANT_LABEL) == Some(&tenant.to_string())).then_some(object)
}

pub(crate) fn written(
    catalog: &ConnectorCatalog,
    stored: Stored,
    now: DateTime<Utc>,
) -> ConnectorInstance {
    let check = Check::Waiting {
        saved_at: saved_at(&stored),
    };
    secret_row(catalog, stored, decide(check, Job::Missing, &[], &[], now))
}

fn secret_row(catalog: &ConnectorCatalog, stored: Stored, decision: Decision) -> ConnectorInstance {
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
        bundled: entry.map(CatalogEntry::bundled_names).unwrap_or_default(),
        condition: decision.condition,
        status: decision.status,
        actions: decision.actions,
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
    decision: Decision,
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
            .map(CatalogEntry::bundled_names)
            .unwrap_or_default(),
        condition: decision.condition,
        status: decision.status,
        actions: decision.actions,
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
