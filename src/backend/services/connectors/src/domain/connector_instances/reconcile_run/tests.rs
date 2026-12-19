use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::{RunError, instances_with_runs, start};
use crate::domain::connector_schedules::{Instance, Tenant};
use crate::infra::instance_stub::{InstanceStub, RECONCILE_ACCOUNT};

type R = Result<(), Box<dyn std::error::Error>>;

const TENANT: &str = "0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f";
const KEY: &str = "9df6d4da4e9c9141d4f6";
const OTHER_TENANT: &str = "1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";

#[tokio::test]
async fn a_write_submits_the_reconcile_run_of_its_instance() -> R {
    let stub = InstanceStub::start().await?;
    let tenant = Tenant::parse_label(TENANT).ok_or("tenant")?;
    let instance = Instance::parse("jira", "main")?;

    let name = start(&stub.cluster(), &Semaphore::new(1), tenant, &instance).await?;

    let workflows = stub.workflows().await;
    let [workflow] = workflows.as_slice() else {
        return Err(format!("one Workflow expected: {workflows:?}").into());
    };
    let request = name
        .strip_prefix(&format!("reconcile-{KEY}-"))
        .ok_or(format!("name {name} lacks the instance key"))?;
    assert!(
        request.len() == 32 && request.bytes().all(|c| c.is_ascii_hexdigit()),
        "{name}"
    );
    assert!(name.len() <= 63, "{name}");
    assert_eq!(workflow["metadata"]["name"], name.as_str());
    assert_eq!(
        workflow["spec"],
        json!({
            "workflowTemplateRef": {"name": "reconcile-instance"},
            "serviceAccountName": RECONCILE_ACCOUNT,
            "ttlStrategy": {"secondsAfterCompletion": 86_400},
            "arguments": {"parameters": [
                {"name": "tenant", "value": TENANT},
                {"name": "connector", "value": "jira"},
                {"name": "source_id", "value": "main"},
            ]}
        })
    );
    assert_eq!(
        workflow["metadata"]["labels"],
        json!({
            "app.kubernetes.io/component": "connector-reconcile",
            "insight.cyberfabric.com/tenant": TENANT,
            "insight.cyberfabric.com/connector": "jira",
            "insight.cyberfabric.com/source-id": "main",
            "workflows.argoproj.io/controller-instanceid": "example-controller",
        })
    );
    Ok(())
}

#[tokio::test]
async fn no_free_sync_action_slot_submits_no_run() -> R {
    let stub = InstanceStub::start().await?;
    let tenant = Tenant::parse_label(TENANT).ok_or("tenant")?;
    let instance = Instance::parse("jira", "main")?;

    let result = start(&stub.cluster(), &Semaphore::new(0), tenant, &instance).await;

    assert!(matches!(result, Err(RunError::Busy)), "{result:?}");
    assert_eq!(stub.workflows().await, Vec::<Value>::new());
    Ok(())
}

#[tokio::test]
async fn the_runs_of_a_tenant_name_only_the_instances_that_the_api_started_for_it() -> R {
    let stub = InstanceStub::start().await?;
    let tenant = Tenant::parse_label(TENANT).ok_or("tenant")?;
    let other = Tenant::parse_label(OTHER_TENANT).ok_or("other tenant")?;
    let slots = Semaphore::new(1);
    start(
        &stub.cluster(),
        &slots,
        tenant,
        &Instance::parse("jira", "main")?,
    )
    .await?;
    start(
        &stub.cluster(),
        &slots,
        other,
        &Instance::parse("github", "shared")?,
    )
    .await?;
    let unlabeled = Instance::parse("zoom", "zoom-main")?;
    for name in [
        "zoom-sync-manual-1".to_owned(),
        format!("reconcile-{}-manual", unlabeled.key(tenant)),
    ] {
        stub.put_workflow(json!({
            "metadata": {
                "name": name,
                "labels": {
                    "insight.cyberfabric.com/tenant": TENANT,
                    "insight.cyberfabric.com/connector": "zoom",
                    "insight.cyberfabric.com/source-id": "zoom-main",
                }
            }
        }))
        .await;
    }

    let runs = instances_with_runs(&stub.cluster(), tenant, None).await?;

    let named: Vec<(&str, &str)> = runs
        .iter()
        .map(|run| (run.connector(), run.source_id()))
        .collect();
    assert_eq!(named, [("jira", "main")]);
    Ok(())
}

#[tokio::test]
async fn more_runs_than_one_page_holds_fail_the_run_list() -> R {
    let stub = InstanceStub::start().await?;
    let tenant = Tenant::parse_label(TENANT).ok_or("tenant")?;
    for run in 0..=1000 {
        stub.put_workflow(json!({
            "metadata": {
                "name": format!("reconcile-{KEY}-{run}"),
                "labels": {
                    "app.kubernetes.io/component": "connector-reconcile",
                    "insight.cyberfabric.com/tenant": TENANT,
                    "insight.cyberfabric.com/connector": "jira",
                    "insight.cyberfabric.com/source-id": "main",
                }
            }
        }))
        .await;
    }

    let runs = instances_with_runs(&stub.cluster(), tenant, None).await;

    assert!(runs.is_err(), "{runs:?}");
    Ok(())
}
