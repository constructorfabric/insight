use std::time::Duration;

use kube::api::{DynamicObject, PostParams};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::domain::connector_schedules::{Instance, Tenant};
use crate::domain::run_history::observer;
use crate::infra::cluster::Cluster;

const CALL_TIMEOUT: Duration = Duration::from_secs(5);
const TEMPLATE: &str = "reconcile-instance";
const RETENTION_SECS: u64 = 86_400;
const CONTROLLER: &str = "workflows.argoproj.io/controller-instanceid";

#[derive(Debug, thiserror::Error)]
pub(crate) enum RunError {
    #[error("every sync action slot is in use")]
    Busy,
    #[error("the cluster connection is unavailable")]
    Disabled,
    #[error("the reconcile CronWorkflow names no service account")]
    NoAccount,
    #[error(transparent)]
    Cluster(#[from] crate::infra::cluster::Error),
    #[error(transparent)]
    Kubernetes(#[from] kube::Error),
    #[error(transparent)]
    Timeout(#[from] tokio::time::error::Elapsed),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// Submits the reconcile run of one instance and answers its Workflow name.
pub(crate) async fn start(
    cluster: &Cluster,
    slots: &Semaphore,
    tenant: Tenant,
    instance: &Instance,
) -> Result<String, RunError> {
    // INVARIANT: the permit lives until the submit ends; it caps concurrent submits.
    let _slot = slots.try_acquire().map_err(|_| RunError::Busy)?;
    let api = observer::workflow_api(cluster).ok_or(RunError::Disabled)?;
    if cluster.reconcile_workflow_name.is_empty() {
        return Err(RunError::NoAccount);
    }
    let reconcile = cluster
        .get(&cluster.reconcile_workflow_name)
        .await?
        .ok_or(RunError::NoAccount)?;
    let account = reconcile
        .data
        .pointer("/spec/workflowSpec/serviceAccountName")
        .and_then(Value::as_str)
        .filter(|account| !account.is_empty())
        .ok_or(RunError::NoAccount)?;
    let controller = reconcile
        .metadata
        .labels
        .as_ref()
        .and_then(|labels| labels.get(CONTROLLER));

    let object = workflow(tenant, instance, account, controller.map(String::as_str))?;
    let created =
        tokio::time::timeout(CALL_TIMEOUT, api.create(&PostParams::default(), &object)).await??;
    Ok(created.metadata.name.unwrap_or_default())
}

fn workflow(
    tenant: Tenant,
    instance: &Instance,
    account: &str,
    controller: Option<&str>,
) -> Result<DynamicObject, serde_json::Error> {
    let name = format!(
        "reconcile-{}-{}",
        instance.key(tenant),
        Uuid::now_v7().simple()
    );
    let mut labels = json!({
        "insight.cyberfabric.com/tenant": tenant.to_string(),
        "insight.cyberfabric.com/connector": instance.connector(),
        "insight.cyberfabric.com/source-id": instance.source_id(),
    });
    if let Some(controller) = controller {
        labels[CONTROLLER] = json!(controller);
    }
    serde_json::from_value(json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Workflow",
        "metadata": {"name": name, "labels": labels},
        "spec": {
            "workflowTemplateRef": {"name": TEMPLATE},
            "serviceAccountName": account,
            "ttlStrategy": {"secondsAfterCompletion": RETENTION_SECS},
            "arguments": {"parameters": [
                {"name": "tenant", "value": tenant.to_string()},
                {"name": "connector", "value": instance.connector()},
                {"name": "source_id", "value": instance.source_id()},
            ]}
        }
    }))
}

#[cfg(test)]
mod tests;
