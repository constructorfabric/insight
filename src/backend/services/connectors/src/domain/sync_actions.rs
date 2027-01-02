use std::time::Duration;

use chrono::{DateTime, Utc};
use kube::Api;
use kube::api::{DynamicObject, ListParams, Patch, PatchParams, PostParams};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::connector_schedules::{self, Instance, Tenant, lock, workflow};
use super::connector_status::{Action, Decision, Job, PauseCause, Status};
use super::run_history::observer::{self, cancellation};
use crate::api::AppState;

const CALL_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PAGES: usize = 10;
const INSTANCE_LABEL: &str = "insight.cyberfabric.com/sync-instance";
const TRIGGER: &str = "insight.cyberfabric.com/trigger-reason";
const CONTROLLER: &str = "workflows.argoproj.io/controller-instanceid";

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("The connector or sync run was not found.")]
    NotFound,
    #[error("Resume the schedule to start a sync.")]
    Paused,
    #[error("Start a sync after the connection check passes.")]
    NotReady,
    #[error("The sync is already running.")]
    Active,
    #[error("The sync changed. Reload the page and try again.")]
    Stale,
    #[error("The sync operation is unavailable.")]
    Unavailable,
    #[error("The sync workflow is invalid.")]
    InvalidWorkflow,
    #[error(transparent)]
    Schedule(#[from] connector_schedules::Error),
    #[error(transparent)]
    Cluster(#[from] crate::infra::cluster::Error),
    #[error(transparent)]
    Kubernetes(#[from] kube::Error),
    #[error(transparent)]
    Database(#[from] sea_orm::DbErr),
    #[error(transparent)]
    Timeout(#[from] tokio::time::error::Elapsed),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub(crate) struct CancelRequest {
    pub execution_started_at: DateTime<Utc>,
}
impl toolkit::api::api_dto::RequestApiDto for CancelRequest {}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct Receipt {
    pub(crate) sync_id: Uuid,
}
impl toolkit::api::api_dto::ResponseApiDto for Receipt {}

pub(crate) async fn start(
    state: &AppState,
    tenant: Tenant,
    instance: &Instance,
    request_id: Uuid,
    decision: Option<&Decision>,
) -> Result<Receipt, Error> {
    connector_schedules::require_configured(&state.ch, tenant, instance).await?;
    let _slot = state
        .schedule_slots
        .try_acquire()
        .map_err(|_| Error::Unavailable)?;
    let api = observer::workflow_api(&state.cluster).ok_or(Error::Unavailable)?;
    let lock = lock::acquire(&state.db, tenant, instance).await?;
    let result = submit(state, &api, tenant, instance, request_id, decision).await;
    if let Err(error) = lock.release().await {
        tracing::warn!(
            %error,
            connector = instance.connector(),
            source_id = instance.source_id(),
            "The sync operation lock release did not complete."
        );
    }
    result
}

async fn submit(
    state: &AppState,
    api: &Api<DynamicObject>,
    tenant: Tenant,
    instance: &Instance,
    request_id: Uuid,
    decision: Option<&Decision>,
) -> Result<Receipt, Error> {
    let name = format!("manual-sync-{}", request_id.simple());
    let label = tenant.to_string();
    if let Some(existing) = tokio::time::timeout(CALL_TIMEOUT, api.get_opt(&name)).await?? {
        return receipt_for(&existing, instance, tenant);
    }

    let cron_name = instance.workflow_name(tenant)?;
    let cron = state
        .cluster
        .get(&cron_name)
        .await?
        .ok_or(Error::NotFound)?;
    if !workflow::identity_matches(&cron, instance, &state.cluster.namespace, tenant) {
        return Err(Error::NotFound);
    }
    // SAFETY: the status misses a suspend by reconcile before a delete, by hand, or after the read.
    let suspended = cron.data.pointer("/spec/suspend").and_then(Value::as_bool) == Some(true);
    let saved = connector_schedules::instance_pauses(
        &state.db,
        &state.cluster,
        tenant,
        std::slice::from_ref(instance),
    )
    .await?
    .of(instance.connector(), instance.source_id());
    sync_gate(Job::Scheduled { suspended }, &saved, decision)?;
    if has_active_run(api, instance, tenant).await? {
        return Err(Error::Active);
    }

    let object = manual_workflow(&cron, instance, &name, &cron_name, &label)?;
    let created =
        tokio::time::timeout(CALL_TIMEOUT, api.create(&PostParams::default(), &object)).await??;
    receipt_for(&created, instance, tenant)
}

pub(crate) fn sync_gate(
    job: Job,
    saved: &[PauseCause],
    decision: Option<&Decision>,
) -> Result<(), Error> {
    match (job, saved, decision) {
        (Job::Scheduled { suspended: true }, _, _) | (_, [_, ..], _) => Err(Error::Paused),
        (_, [], Some(decision)) if decision.actions.contains(&Action::SyncNow) => Ok(()),
        (
            _,
            [],
            Some(Decision {
                status: Status::Paused { .. },
                ..
            }),
        ) => Err(Error::Paused),
        (_, [], Some(_) | None) => Err(Error::NotReady),
    }
}

fn receipt_for(
    object: &DynamicObject,
    instance: &Instance,
    tenant: Tenant,
) -> Result<Receipt, Error> {
    let run = observer::identify(object).ok_or(Error::InvalidWorkflow)?;
    if run.tenant != tenant || !instance.matches(&run.connector, &run.source) {
        return Err(Error::NotFound);
    }
    let sync_id = Uuid::parse_str(&run.uid).map_err(|_| Error::InvalidWorkflow)?;
    Ok(Receipt { sync_id })
}

async fn has_active_run(
    api: &Api<DynamicObject>,
    instance: &Instance,
    tenant: Tenant,
) -> Result<bool, Error> {
    let mut params = ListParams::default()
        .labels("workflows.argoproj.io/completed!=true")
        .limit(100);
    for _ in 0..MAX_PAGES {
        let list = tokio::time::timeout(CALL_TIMEOUT, api.list(&params)).await??;
        if list.items.iter().any(|workflow| {
            observer::identify(workflow).is_some_and(|run| {
                run.finished_at.is_none()
                    && run.tenant == tenant
                    && instance.matches(&run.connector, &run.source)
            })
        }) {
            return Ok(true);
        }
        let Some(token) = list.metadata.continue_.filter(|token| !token.is_empty()) else {
            return Ok(false);
        };
        params = params.continue_token(&token);
    }
    Err(Error::Unavailable)
}

fn manual_workflow(
    cron: &DynamicObject,
    instance: &Instance,
    name: &str,
    cron_name: &str,
    tenant: &str,
) -> Result<DynamicObject, Error> {
    let spec = &cron.data["spec"]["workflowSpec"];
    if spec["workflowTemplateRef"] != json!({"name":"ingestion-pipeline"}) {
        return Err(Error::InvalidWorkflow);
    }
    let parameters = spec
        .pointer("/arguments/parameters")
        .and_then(Value::as_array)
        .ok_or(Error::InvalidWorkflow)?;
    let connection = format!(
        "{}-{}-{tenant}-conn",
        instance.connector(),
        instance.source_id()
    );
    if !matches_parameter(parameters, "connection_name", &connection)
        || !matches_parameter(parameters, "data_source", instance.connector())
    {
        return Err(Error::InvalidWorkflow);
    }
    let mut parameters = parameters.clone();
    if !matches_parameter(&parameters, "sync_dedup", "true")
        || parameters
            .iter()
            .any(|parameter| parameter["name"] == "dbt_full_refresh")
    {
        return Err(Error::InvalidWorkflow);
    }
    parameters.push(json!({"name":"dbt_full_refresh","value":"false"}));
    let mut labels = json!({
        INSTANCE_LABEL: cron_name,
        "insight.cyberfabric.com/connector": instance.connector(),
        "insight.cyberfabric.com/tenant": tenant,
    });
    if let Some(controller) = cron
        .metadata
        .labels
        .as_ref()
        .and_then(|labels| labels.get(CONTROLLER))
    {
        labels[CONTROLLER] = json!(controller);
    }
    Ok(serde_json::from_value(json!({
        "apiVersion":"argoproj.io/v1alpha1",
        "kind":"Workflow",
        "metadata": {
            "name": name,
            "namespace": cron.metadata.namespace,
            "labels": labels,
            "annotations": {TRIGGER: "manual"}
        },
        "spec": {
            "workflowTemplateRef": spec["workflowTemplateRef"],
            "ttlStrategy": {"secondsAfterCompletion": 86_400},
            "arguments": {"parameters": parameters}
        }
    }))?)
}

fn matches_parameter(parameters: &[Value], name: &str, expected: &str) -> bool {
    let mut matches = parameters.iter().filter(|item| item["name"] == name);
    matches.next().is_some_and(|item| item["value"] == expected) && matches.next().is_none()
}

pub(crate) async fn cancel(
    state: &AppState,
    tenant: Tenant,
    instance: &Instance,
    sync_id: Uuid,
    request: CancelRequest,
) -> Result<Receipt, Error> {
    let _slot = state
        .schedule_slots
        .try_acquire()
        .map_err(|_| Error::Unavailable)?;
    let api = observer::workflow_api(&state.cluster).ok_or(Error::Unavailable)?;
    let name = workflow_name(state, tenant, instance, sync_id).await?;
    for _ in 0..3 {
        match cancel_current(&api, &name, tenant, instance, sync_id, &request).await {
            Err(Error::Kubernetes(kube::Error::Api(error))) if error.code == 409 => {}
            result => return result,
        }
    }
    Err(Error::Stale)
}

async fn cancel_current(
    api: &Api<DynamicObject>,
    name: &str,
    tenant: Tenant,
    instance: &Instance,
    sync_id: Uuid,
    request: &CancelRequest,
) -> Result<Receipt, Error> {
    let object = tokio::time::timeout(CALL_TIMEOUT, api.get_opt(name)).await??;
    let Some(object) = object else {
        return Ok(Receipt { sync_id });
    };
    let run = observer::identify(&object).ok_or(Error::NotFound)?;
    if Uuid::parse_str(&run.uid).ok() != Some(sync_id)
        || run.tenant != tenant
        || !instance.matches(&run.connector, &run.source)
    {
        return Err(Error::NotFound);
    }
    if run.execution != request.execution_started_at
        && cancellation::requested(&object, &run).is_none()
    {
        return Err(Error::Stale);
    }
    if run.finished_at.is_some() || cancellation::requested(&object, &run).is_some() {
        return Ok(Receipt { sync_id });
    }
    let patch = cancellation::request_patch(&object, &run).ok_or(Error::InvalidWorkflow)?;
    tokio::time::timeout(
        CALL_TIMEOUT,
        api.patch(name, &PatchParams::default(), &Patch::Merge(patch)),
    )
    .await??;
    Ok(Receipt { sync_id })
}

async fn workflow_name(
    state: &AppState,
    tenant: Tenant,
    instance: &Instance,
    sync_id: Uuid,
) -> Result<String, Error> {
    let row = state.db.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::MySql,
        "SELECT workflow_name FROM ingestion_runs WHERE sync_id=? AND stand=? AND insight_tenant_id=? AND connector=? AND source_id=?",
        [
            sync_id.to_string().into(),
            state.cluster.namespace.as_str().into(),
            tenant.id().into(),
            instance.connector().into(),
            instance.source_id().into(),
        ],
    )).await?.ok_or(Error::NotFound)?;
    Ok(row.try_get("", "workflow_name")?)
}

#[cfg(test)]
mod tests {
    use super::super::connector_status::{Condition, Connection};
    use super::*;

    fn cron(connection: &str) -> Result<DynamicObject, serde_json::Error> {
        serde_json::from_value(json!({
            "apiVersion":"argoproj.io/v1alpha1","kind":"CronWorkflow",
            "metadata":{
                "namespace":"example","labels":{CONTROLLER:"example-controller"}
            },
            "spec":{"workflowSpec":{
                "serviceAccountName":"example-reconcile",
                "workflowTemplateRef":{"name":"ingestion-pipeline"},
                "arguments":{"parameters":[
                    {"name":"connection_name","value":connection},
                    {"name":"insight_source_id","value":"main"},
                    {"name":"data_source","value":"example"},
                    {"name":"sync_dedup","value":"true"},
                    {"name":"sync_resources","value":"{}"}
                ]}
            }}
        }))
    }

    #[test]
    fn a_manual_run_takes_its_account_from_the_pipeline_template() -> anyhow::Result<()> {
        let instance = Instance::parse("example", "main")?;
        let named = cron("example-main-example-tenant-conn")?;
        let mut unnamed = named.clone();
        unnamed.data["spec"]["workflowSpec"]
            .as_object_mut()
            .and_then(|spec| spec.remove("serviceAccountName"))
            .ok_or_else(|| anyhow::anyhow!("the schedule names no account"))?;

        for schedule in [&named, &unnamed] {
            let run = manual_workflow(
                schedule,
                &instance,
                "manual-example",
                "example-main-sync",
                "example-tenant",
            )?;
            assert_eq!(run.data["spec"].get("serviceAccountName"), None);
        }
        Ok(())
    }

    #[test]
    fn manual_run_uses_the_same_connection_template_and_resources() -> anyhow::Result<()> {
        let instance = Instance::parse("example", "main")?;
        let cron = cron("example-main-example-tenant-conn")?;
        let run = manual_workflow(
            &cron,
            &instance,
            "manual-example",
            "example-main-sync",
            "example-tenant",
        )?;
        let spec = &run.data["spec"];
        assert_eq!(spec["workflowTemplateRef"]["name"], "ingestion-pipeline");
        let params = spec["arguments"]["parameters"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("missing parameters"))?;
        assert!(matches_parameter(
            params,
            "connection_name",
            "example-main-example-tenant-conn"
        ));
        assert!(matches_parameter(params, "sync_resources", "{}"));
        assert!(matches_parameter(params, "dbt_full_refresh", "false"));
        let labels = run
            .metadata
            .labels
            .ok_or_else(|| anyhow::anyhow!("missing labels"))?;
        assert_eq!(labels[INSTANCE_LABEL], "example-main-sync");
        assert_eq!(labels[CONTROLLER], "example-controller");
        Ok(())
    }

    #[derive(Debug, serde::Serialize, clickhouse::Row)]
    struct Configured {
        connector: String,
    }

    #[tokio::test]
    async fn a_caller_whose_tenant_lacks_the_instance_is_refused_before_it_takes_a_sync_slot()
    -> anyhow::Result<()> {
        let warehouse = clickhouse::test::Mock::new();
        warehouse.add(clickhouse::test::handlers::provide(Vec::<Configured>::new()));
        let state = AppState {
            db: sea_orm::MockDatabase::new(sea_orm::DatabaseBackend::MySql).into_connection(),
            ch: insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                warehouse.url(),
                "example",
            )),
            identity: insight_identity::IdentityClient::new("")?,
            cluster: crate::infra::cluster::Cluster::disabled(),
            schedule_slots: tokio::sync::Semaphore::new(0),
            status_slots: tokio::sync::Semaphore::new(4),
            schedule_db_timeout: crate::domain::connector_schedules::DB_TIMEOUT,
            audit: insight_audit::Emitter::disabled("connectors"),
        };
        let instance = Instance::parse("example", "main")?;

        let result = start(
            &state,
            crate::infra::cluster_stub::TENANT,
            &instance,
            Uuid::now_v7(),
            Some(&Decision {
                condition: Condition {
                    connection: Connection::Confirmed,
                    pause: None,
                },
                status: Status::Working,
                actions: vec![Action::SyncNow],
            }),
        )
        .await;

        assert!(
            matches!(
                result,
                Err(Error::Schedule(connector_schedules::Error::NotFound { .. }))
            ),
            "a caller outside the tenant of the instance must be refused for the instance, \
             not for full sync slots: {result:?}"
        );
        Ok(())
    }

    #[test]
    fn wrong_connection_parameters_cannot_launch_a_run() -> anyhow::Result<()> {
        let instance = Instance::parse("example", "main")?;
        let cron = cron("example-different-example-tenant-conn")?;
        let result = manual_workflow(
            &cron,
            &instance,
            "manual-example",
            "example-main-sync",
            "example-tenant",
        );
        assert!(matches!(result, Err(Error::InvalidWorkflow)));
        Ok(())
    }
}

#[cfg(test)]
mod live_tests;
