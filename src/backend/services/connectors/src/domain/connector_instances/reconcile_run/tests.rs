use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::{RunError, start};
use crate::domain::connector_schedules::{Instance, Tenant};
use crate::infra::connector_secrets_stub::{RECONCILE_ACCOUNT, SecretsStub};

type R = Result<(), Box<dyn std::error::Error>>;

const TENANT: &str = "0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f";
const KEY: &str = "9df6d4da4e9c9141d4f6";

#[tokio::test]
async fn a_write_submits_the_reconcile_run_of_its_instance() -> R {
    let stub = SecretsStub::start().await?;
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
    let stub = SecretsStub::start().await?;
    let tenant = Tenant::parse_label(TENANT).ok_or("tenant")?;
    let instance = Instance::parse("jira", "main")?;

    let result = start(&stub.cluster(), &Semaphore::new(0), tenant, &instance).await;

    assert!(matches!(result, Err(RunError::Busy)), "{result:?}");
    assert_eq!(stub.workflows().await, Vec::<Value>::new());
    Ok(())
}
