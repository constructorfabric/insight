use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::{RunError, instances_with_runs, start};
use crate::domain::connector_schedules::{Instance, Tenant};
use crate::infra::instance_stub::InstanceStub;

type R = Result<(), Box<dyn std::error::Error>>;

const TENANT: &str = "0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f";
const OTHER_TENANT: &str = "1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
const KEY: &str = "9df6d4da4e9c9141d4f6";
const EARLIER_RUN: &str = "reconcile-9df6d4da4e9c9141d4f6-0001";
const OTHER_INSTANCE_RUN: &str = "reconcile-65ee9a4c1f7da8867754-0001";
const OTHER_TENANT_RUN: &str = "reconcile-52092c0fe88e67cf1fe4-0001";
const NEWER_RUN: &str = "reconcile-9df6d4da4e9c9141d4f6-ffffffffffffffffffffffffffffffff";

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

    // INVARIANT: a chart test checks this file against the admission policy.
    let mut expected: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/helm/tests/reconcile-run.json"
    )))?;
    expected["metadata"]["name"] = json!(name);
    expected["metadata"]["uid"] = workflow["metadata"]["uid"].clone();
    assert_eq!(workflow, &expected);
    Ok(())
}

#[tokio::test]
async fn an_absent_reconcile_loop_submits_no_run() -> R {
    let stub = InstanceStub::start().await?;
    let cluster = stub
        .cluster()
        .with_reconcile_workflow("example-absent-loop".to_owned());
    let tenant = Tenant::parse_label(TENANT).ok_or("tenant")?;
    let instance = Instance::parse("jira", "main")?;

    let result = start(&cluster, &Semaphore::new(1), tenant, &instance).await;

    assert!(
        matches!(result, Err(RunError::NoReconcileLoop)),
        "{result:?}"
    );
    assert_eq!(stub.workflows().await, Vec::<Value>::new());
    Ok(())
}

#[tokio::test(start_paused = true)]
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

fn run(name: &str, tenant: &str, source_id: &str) -> Value {
    json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Workflow",
        "metadata": {"name": name, "labels": {
            "app.kubernetes.io/component": "connector-reconcile",
            "insight.cyberfabric.com/tenant": tenant,
            "insight.cyberfabric.com/connector": "jira",
            "insight.cyberfabric.com/source-id": source_id,
        }},
        "spec": {"workflowTemplateRef": {"name": "reconcile-instance"}}
    })
}

async fn names(stub: &InstanceStub) -> Vec<String> {
    let workflows = stub.workflows().await;
    workflows
        .iter()
        .filter_map(|workflow| workflow["metadata"]["name"].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn a_write_deletes_the_earlier_runs_of_its_instance_and_no_other_workflow() -> R {
    let stub = InstanceStub::start().await?;
    let tenant = Tenant::parse_label(TENANT).ok_or("tenant")?;
    let instance = Instance::parse("jira", "main")?;
    let earlier = [
        run(EARLIER_RUN, TENANT, "main"),
        run(&format!("reconcile-{KEY}-0002"), TENANT, "main"),
    ];
    let mut other_component = run(&format!("reconcile-{KEY}-0004"), TENANT, "main");
    other_component["metadata"]["labels"]["app.kubernetes.io/component"] = json!("example-other");
    let kept = [
        run(OTHER_INSTANCE_RUN, TENANT, "second"),
        run(OTHER_TENANT_RUN, OTHER_TENANT, "main"),
        run("example-manual-0001", TENANT, "main"),
        run(&format!("reconcile-{KEY}-0003"), OTHER_TENANT, "main"),
        other_component,
        json!({
            "apiVersion": "argoproj.io/v1alpha1",
            "kind": "Workflow",
            "metadata": {"name": "example-sync-0001", "labels": {
                "insight.cyberfabric.com/tenant": TENANT,
                "insight.cyberfabric.com/connector": "jira",
            }},
            "spec": {"workflowTemplateRef": {"name": "ingestion-pipeline"}}
        }),
    ];
    for workflow in earlier.into_iter().chain(kept.clone()) {
        stub.put_workflow(workflow).await;
    }

    let name = start(&stub.cluster(), &Semaphore::new(1), tenant, &instance).await?;

    let workflows = stub.workflows().await;
    let (submitted, remaining) = workflows.split_last().ok_or("no Workflow")?;
    assert_eq!(remaining, kept);
    assert_eq!(submitted["metadata"]["name"], name.as_str());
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

#[tokio::test]
async fn a_write_keeps_a_run_of_its_instance_named_after_its_own_run() -> R {
    let stub = InstanceStub::start().await?;
    let tenant = Tenant::parse_label(TENANT).ok_or("tenant")?;
    let instance = Instance::parse("jira", "main")?;
    stub.put_workflow(run(EARLIER_RUN, TENANT, "main")).await;
    stub.put_workflow(run(NEWER_RUN, TENANT, "main")).await;

    let name = start(&stub.cluster(), &Semaphore::new(1), tenant, &instance).await?;

    assert_eq!(names(&stub).await, vec![NEWER_RUN.to_owned(), name]);
    Ok(())
}

#[tokio::test]
async fn a_run_that_is_already_gone_does_not_stop_the_submit() -> R {
    let stub = InstanceStub::start().await?;
    let tenant = Tenant::parse_label(TENANT).ok_or("tenant")?;
    let instance = Instance::parse("jira", "main")?;
    stub.put_workflow(run(EARLIER_RUN, TENANT, "main")).await;
    stub.expire_workflows_on_delete().await;

    let name = start(&stub.cluster(), &Semaphore::new(1), tenant, &instance).await?;

    assert_eq!(names(&stub).await, vec![name]);
    Ok(())
}

#[tokio::test]
async fn a_busy_slot_that_frees_within_five_seconds_still_submits() -> R {
    let stub = InstanceStub::start().await?;
    let tenant = Tenant::parse_label(TENANT).ok_or("tenant")?;
    let instance = Instance::parse("jira", "main")?;
    let slots = Arc::new(Semaphore::new(1));
    let busy = Arc::clone(&slots).acquire_owned().await?;
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        drop(busy);
    });

    let name = start(&stub.cluster(), &slots, tenant, &instance).await?;

    assert_eq!(names(&stub).await, vec![name]);
    Ok(())
}
