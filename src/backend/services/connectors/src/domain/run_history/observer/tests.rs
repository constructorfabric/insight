use super::*;
use serde_json::{Value, json};

use crate::domain::connector_schedules::resources::PARAMETER;
use crate::domain::run_history::TEST_TENANT;
use crate::domain::run_history::history::{PlacementWait, RunStageWait};

fn at(hours: i64) -> DateTime<Utc> {
    DateTime::UNIX_EPOCH + chrono::Duration::hours(hours)
}

fn workflow(status: &Value) -> serde_json::Result<DynamicObject> {
    serde_json::from_value(json!({
        "apiVersion":"argoproj.io/v1alpha1","kind":"Workflow",
        "metadata":{"name":"example-sync","uid":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            "resourceVersion":"15","creationTimestamp":at(1)},
        "spec":{"workflowTemplateRef":{"name":"ingestion-pipeline"},"arguments":{"parameters":[
            {"name":"data_source","value":"jira"},{"name":"connection_name","value":"jira-example-10000000-0000-4000-8000-000000000001-conn"},
            {"name":"insight_source_id","value":"example"}
        ]}},
        "status":status,
    }))
}

#[test]
fn history_records_stage_overrides_from_the_workflow_patches() -> Result<()> {
    let fixture = crate::test_support::ResourceParameterFixture::load()?;
    let case = fixture
        .cases
        .iter()
        .find(|case| case.name == "everything set")
        .context("missing resource case")?;
    let names = fixture.parameters;
    let mut workflow = workflow(&json!({}))?;
    let sync = json!({"name": names.sync, "value": case.sync_resources});
    let dbt = json!({"name": names.dbt, "value": case.dbt_pod_patch});
    let identity = json!({"name": names.identity, "value": case.identity_pod_patch});
    let empty_dbt = json!({"name": names.dbt, "value": "{}"});
    let empty_identity = json!({"name": names.identity, "value": "{}"});
    let dbt_settings = json!({
        "dbt_cpu_millis":2000, "dbt_memory_bytes":2_147_483_648_u64,
        "dbt_query_memory_bytes":5_368_709_120_u64
    });
    let identity_settings = json!({"identity_cpu_millis":250, "identity_memory_bytes":536_870_912});
    let default = Value::Null;

    for (label, parameters, expected_dbt, expected_identity, expected_bronze) in [
        (
            "legacy",
            vec![&sync],
            &default,
            &default,
            json!({"airbyte_cpu_millis":1000, "airbyte_memory_bytes":1_073_741_824_u64}),
        ),
        (
            "empty patches",
            vec![&sync, &empty_dbt, &empty_identity],
            &default,
            &default,
            json!({"airbyte_cpu_millis":1000, "airbyte_memory_bytes":1_073_741_824_u64}),
        ),
        (
            "patches only",
            vec![&dbt, &identity],
            &dbt_settings,
            &identity_settings,
            Value::Null,
        ),
    ] {
        workflow.data["spec"]["arguments"]["parameters"] = json!(parameters);
        let mut stages = [
            "bronze",
            "transform-staging",
            "connector-checks",
            "identity-seed",
        ]
        .map(|stage| StageSnapshot::new(stage, 1, at(1)));
        observe_resources(&workflow, &mut stages);
        assert_eq!(
            json!(stages[1].resources),
            *expected_dbt,
            "{label}: dbt transform"
        );
        assert_eq!(
            json!(stages[2].resources),
            *expected_dbt,
            "{label}: connector checks"
        );
        assert_eq!(
            json!(stages[3].resources),
            *expected_identity,
            "{label}: identity"
        );
        assert_eq!(
            json!(stages[0].resources),
            expected_bronze,
            "{label}: bronze"
        );
    }
    Ok(())
}

#[test]
fn identity_query_attribution_survives_pod_deletion() {
    let pod = uuid::Uuid::new_v4();
    let status = json!({"nodes": {"identity": {
        "id": "identity", "displayName": "identity-seed", "type": "Pod", "phase": "Failed",
        "startedAt": at(1), "finishedAt": at(2),
        "outputs": {"parameters": [{"name": "query-pod-uid", "value": pod}]}
    }}});

    let stages = nodes::transforms(&status, &HashMap::new(), Some(at(2)));
    assert_eq!(stages.len(), 1);
    assert_eq!(stages[0].query_pod, Some(pod));
}

#[test]
fn pending_pipeline_records_the_connection_lock_and_holder_before_bronze() -> Result<()> {
    let lock = "example/Mutex/example-conn";
    let mut wf = workflow(&json!({
        "startedAt": at(1),
        "synchronization": {"mutex": {"waiting": [
            {"mutex": lock, "holder": "example/earlier-sync/node"}
        ]}},
        "nodes": {"root": {
            "type": "DAG", "templateName": "pipeline", "phase": "Pending",
            "startedAt": at(2), "synchronizationStatus": {"waiting": lock}
        }}
    }))?;
    let pods = HashMap::new();
    let (stage, lookup) =
        bronze::current_observation(&wf, at(1), &pods, None).context("missing bronze attempt")?;
    assert_eq!(stage.status, "queued");
    assert!(!lookup);
    assert_eq!(stage.started_at, None);
    assert_eq!(stage.job, None);
    let wait = stage.wait.context("missing connection lock")?;
    assert_eq!(wait.kind, WaitKind::Connection);
    assert_eq!(wait.started_at, at(2));
    assert_eq!(wait.holder.as_deref(), Some("earlier-sync"));

    assert!(
        bronze::snapshot(&wf, at(1), &pods, Some(at(3)))
            .wait
            .is_none()
    );
    wf.data["status"]["nodes"]["root"]["phase"] = json!("Running");
    assert!(bronze::snapshot(&wf, at(1), &pods, None).wait.is_none());
    Ok(())
}

fn waiting_pipeline() -> serde_json::Result<DynamicObject> {
    workflow(&json!({"startedAt":at(1), "nodes": {"root": {
        "type":"DAG", "templateName":"pipeline", "phase":"Pending",
        "startedAt":at(1), "synchronizationStatus":{"waiting":"example/Mutex/example-conn"}
    }}}))
}

#[test]
fn seven_hours_on_the_connection_lock_never_expire() -> Result<()> {
    let mut wf = waiting_pipeline()?;
    let (mut run, _) = identity(&wf, at(8), false).context("missing workflow")?;
    run.stages
        .push(bronze::snapshot(&wf, at(1), &HashMap::new(), None));
    assert_eq!(run.stages[0].status, "queued");
    assert!(timeout::expired(&run, at(8)).is_none());
    wf.metadata.annotations.get_or_insert_default().insert(
        timeout::ANNOTATION.into(),
        json!({"uid":run.uid,"execution":run.execution,"stage":"bronze","attempt":1}).to_string(),
    );
    timeout::apply(&wf, &mut run);
    assert_eq!(run.stages[0].status, "queued");
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL"]
async fn coalescing_closes_the_open_bronze_attempt_and_lock_at_workflow_end() -> Result<()> {
    use sea_orm::Database;
    use sea_orm_migration::MigratorTrait;

    use crate::domain::run_history::history;
    use crate::migration::Migrator;

    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    Migrator::up(&db, None).await?;
    let stand = uuid::Uuid::new_v4().to_string();
    let mut wf = waiting_pipeline()?;
    wf.metadata.uid = Some(uuid::Uuid::new_v4().to_string());
    let (mut run, _) = identity(&wf, at(2), false).context("missing workflow")?;
    run.stages
        .push(bronze::snapshot(&wf, at(1), &HashMap::new(), None));
    store::save(&db, &stand, &run, at(2)).await?;

    wf.metadata.annotations.get_or_insert_default().insert(
        "insight.cyberfabric.com/sync-admission".into(),
        "coalesced".into(),
    );
    wf.data["status"] = json!({"startedAt":at(1),"phase":"Succeeded","finishedAt":at(8)});
    let (run, has_bronze) = identity(&wf, at(9), false).context("missing workflow")?;
    assert!(!has_bronze);
    store::save(&db, &stand, &run, at(9)).await?;
    store::save(&db, &stand, &run, at(10)).await?;
    let runs = history::runs(&db, &stand, "jira", TEST_TENANT, Some("example")).await?;
    let stage = &runs[0].stages[0];
    assert_eq!(stage.finished_at, Some(at(8)));
    assert_eq!(stage.status, "coalesced");
    assert_eq!(stage.reason, None);
    assert_eq!(json!(stage.waits[0])["ended_at"], json!(at(8)));
    Ok(())
}

#[test]
fn argo_lock_holder_is_distinct_from_placement() -> Result<()> {
    let mut workflow = workflow(&json!({
        "phase":"Running",
        "synchronization":{"mutex":{"waiting":[{"mutex":"example/Mutex/ch-staging","holder":"example/holder/id"}]}},
        "nodes":{
            "staging":{"id":"staging","displayName":"transform-jira-staging","type":"Pod","phase":"Pending",
                "startedAt":at(1),"synchronizationStatus":{"waiting":"example/Mutex/ch-staging"}},
            "identity":{"id":"identity","displayName":"identity-seed","type":"Pod","phase":"Pending",
                "startedAt":at(1),"message":"Pod is forbidden: exceeded quota: fixture"}
        }
    }))?;
    let arguments = workflow.data["spec"]["arguments"].clone();
    workflow.data["spec"] = json!({
        "entrypoint":"run",
        "templates":[{"name":"run","steps":[[{"name":"pipeline",
            "templateRef":{"name":"ingestion-pipeline","template":"pipeline"},
            "arguments":arguments
        }]]}]
    });
    let status = &workflow.data["status"];
    let (mut run, has_bronze) =
        identity(&workflow, at(8), false).context("expected ingestion pipeline")?;
    assert!(has_bronze);
    let pods = HashMap::new();
    run.stages = nodes::transforms(status, &pods, None);
    run.stages
        .push(bronze::snapshot(&workflow, run.created_at, &pods, None));
    let wait = |stage| {
        run.stages
            .iter()
            .find(|s| s.stage == stage)
            .and_then(|s| s.wait.as_ref())
    };

    let lock = wait("transform-jira-staging").context("missing writer lock")?;
    assert_eq!(lock.kind, WaitKind::Lock);
    assert_eq!(lock.holder.as_deref(), Some("holder"));
    assert_eq!(
        wait("identity-seed").map(|wait| wait.kind),
        Some(WaitKind::Placement)
    );
    Ok(())
}

#[test]
fn ignores_a_semaphore_wait() -> Result<()> {
    let workflow = workflow(&json!({
        "phase":"Running",
        "nodes":{
            "checks":{"id":"checks","displayName":"connector-checks","type":"Pod","phase":"Pending",
                "startedAt":at(3),"synchronizationStatus":{"waiting":"example/ConfigMap/example/permits"}}
        }
    }))?;
    let checks = &nodes::transforms(&workflow.data["status"], &HashMap::new(), None)[0];
    assert!(checks.wait.is_none());
    Ok(())
}

#[test]
fn stops_no_workflow_after_gold_is_ready() -> Result<()> {
    let workflow = workflow(&json!({"phase":"Running"}))?;
    let (mut run, _) = identity(&workflow, at(9), false).context("expected ingestion pipeline")?;
    let mut gold = StageSnapshot::new("transform-jira-silver", 1, at(1));
    gold.status = "succeeded";
    gold.finished_at = Some(at(2));
    let mut waiting = StageSnapshot::new("connector-checks", 1, at(2));
    waiting.status = "queued";
    waiting.wait = Some(nodes::wait(WaitKind::Placement, at(2), None));
    run.stages = vec![gold, waiting];
    assert!(timeout::expired(&run, at(9)).is_none());
    run.stages[0].finished_at = None;
    run.stages[1].stage = "transform-jira-staging";
    run.stages[1].wait = Some(nodes::wait(WaitKind::Lock, at(2), None));
    assert!(timeout::expired(&run, at(9)).is_none());
    Ok(())
}

#[test]
fn post_sync_checks_never_expire_even_with_a_writer_lock() -> Result<()> {
    let workflow = workflow(&json!({"phase":"Running"}))?;
    let (mut run, _) = identity(&workflow, at(8), false).context("expected ingestion pipeline")?;
    let mut checks = StageSnapshot::new("connector-checks", 1, at(1));
    checks.status = "queued";
    checks.wait = Some(nodes::wait(WaitKind::Lock, at(1), None));
    run.stages.push(checks);
    assert!(timeout::expired(&run, at(8)).is_none());
    Ok(())
}

#[test]
fn stops_strictly_after_six_hours_and_only_for_writer_locks() -> Result<()> {
    let workflow = workflow(&json!({"phase":"Running"}))?;
    let (mut run, _) = identity(&workflow, at(8), false).context("expected ingestion pipeline")?;
    for (kind, stop) in [
        (WaitKind::Connection, false),
        (WaitKind::Placement, false),
        (WaitKind::Lock, true),
    ] {
        let mut attempt = StageSnapshot::new("transform-staging", 1, at(1));
        attempt.status = "queued";
        attempt.wait = Some(nodes::wait(kind, at(1), None));
        run.stages = vec![attempt];
        assert!(
            timeout::expired(&run, at(7)).is_none(),
            "{kind:?} at exactly six hours"
        );
        assert_eq!(
            timeout::expired(&run, at(8)).is_some(),
            stop,
            "{kind:?} after six hours"
        );
    }
    Ok(())
}

#[test]
fn bronze_launch_receipts_set_the_two_not_started_reasons() -> Result<()> {
    let mut workflow = workflow(&json!({"phase":"Failed","startedAt":at(1),"finishedAt":at(2)}))?;
    for (outcome, reason) in [
        ("rejected", "airbyte_launch_rejected"),
        ("unconfirmed", "airbyte_launch_unconfirmed"),
        ("unreadable", "airbyte_launch_unreadable"),
    ] {
        workflow
            .metadata
            .annotations
            .get_or_insert_default()
            .insert(
                "insight.cyberfabric.com/airbyte-launch".into(),
                json!({
                    "workflow_uid":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                "workflow_started_at":at(1),"attempt":1,
                "connection":"11111111-1111-1111-1111-111111111111","outcome":outcome
                })
                .to_string(),
            );
        let attempt = bronze::snapshot(&workflow, at(1), &HashMap::new(), Some(at(2)));
        assert_eq!(attempt.status, "not_started", "{outcome}");
        assert_eq!(attempt.reason.as_deref(), Some(reason), "{outcome}");
        assert!(attempt.started_at.is_none(), "{outcome}");
        assert_eq!(attempt.finished_at, Some(at(2)), "{outcome}");
    }
    Ok(())
}

#[tokio::test]
async fn stop_patches_uid_and_version_and_ignores_placement_or_running_stages() -> Result<()> {
    use axum::{Json, Router, extract::State, routing::patch};
    use tokio::{net::TcpListener, sync::Mutex};

    async fn capture(
        State(patches): State<Arc<Mutex<Vec<Value>>>>,
        Json(body): Json<Value>,
    ) -> Json<Value> {
        patches.lock().await.push(body);
        Json(
            json!({"apiVersion":"argoproj.io/v1alpha1","kind":"Workflow","metadata":{"name":"example-sync"}}),
        )
    }

    let patches = Arc::new(Mutex::new(Vec::new()));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let config = kube::Config::new(format!("http://{}", listener.local_addr()?).parse()?);
    let server = Router::new()
        .route(
            "/apis/argoproj.io/v1alpha1/namespaces/example/workflows/example-sync",
            patch(capture),
        )
        .with_state(Arc::clone(&patches));
    let task = tokio::spawn(async move { axum::serve(listener, server).await });
    let resource = ApiResource::from_gvk(&GroupVersionKind::gvk(
        "argoproj.io",
        "v1alpha1",
        "Workflow",
    ));
    let api = Api::namespaced_with(kube::Client::try_from(config)?, "example", &resource);
    let mut object = workflow(&json!({"startedAt":at(1),"phase":"Running"}))?;
    let (mut run, _) = identity(&object, at(8), false).context("workflow fixture")?;

    let mut stage = StageSnapshot::new("transform-staging", 1, at(1));
    stage.wait = Some(nodes::wait(WaitKind::Placement, at(1), None));
    stage.status = "queued";
    run.stages.push(stage);
    timeout::stop(&api, &object, &run, at(8)).await?;
    run.stages[0].wait = Some(nodes::wait(WaitKind::Lock, at(1), None));
    run.stages[0].started_at = Some(at(2));
    timeout::stop(&api, &object, &run, at(8)).await?;
    assert!(
        patches.lock().await.is_empty(),
        "a placement or running stage was stopped"
    );

    run.stages[0].started_at = None;
    timeout::stop(&api, &object, &run, at(8)).await?;
    let sent = patches.lock().await;
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0]["metadata"]["uid"],
        "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
    );
    assert_eq!(sent[0]["metadata"]["resourceVersion"], "15");
    assert_eq!(sent[0]["spec"]["shutdown"], "Terminate");
    let marker = sent[0]["metadata"]["annotations"][timeout::ANNOTATION]
        .as_str()
        .context("timeout marker")?;
    object
        .metadata
        .annotations
        .get_or_insert_default()
        .insert(timeout::ANNOTATION.into(), marker.into());
    drop(sent);
    object.data["spec"]["shutdown"] = json!("Terminate");
    timeout::stop(&api, &object, &run, at(8)).await?;
    assert_eq!(
        patches.lock().await.len(),
        1,
        "a stopped Workflow was patched again"
    );
    task.abort();

    run.finished_at = Some(at(8));
    timeout::apply(&object, &mut run);
    assert_eq!(run.status, Some("wait_timeout"));
    Ok(())
}

#[test]
fn only_the_stopped_workflow_execution_uses_the_timeout_marker() -> Result<()> {
    let mut wf = workflow(&json!({"phase":"Succeeded","startedAt":at(2),"finishedAt":at(3)}))?;
    for (uid, execution) in [
        ("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb", at(2)),
        ("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa", at(1)),
    ] {
        wf.metadata.annotations.get_or_insert_default().insert(
            timeout::ANNOTATION.into(),
            json!({
                "uid":uid,"execution":execution,"stage":"transform-staging","attempt":1,
            })
            .to_string(),
        );
        let (mut run, _) = identity(&wf, at(3), false).context("workflow fixture")?;
        run.stages
            .push(StageSnapshot::new("transform-staging", 1, at(2)));
        timeout::apply(&wf, &mut run);
        assert_eq!(run.status, Some("succeeded"), "{uid} at {execution}");
    }
    Ok(())
}

#[test]
fn bronze_uses_argo_receipt_when_the_annotation_write_fails() -> Result<()> {
    let pending = json!({
        "workflow_uid":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "workflow_started_at":at(1),"attempt":1,
        "connection":"11111111-1111-1111-1111-111111111111","outcome":"pending"
    });
    let mut rejected = pending.clone();
    rejected["outcome"] = json!("rejected");
    let mut wf = workflow(
        &json!({"phase":"Failed","startedAt":at(1),"finishedAt":at(2),"nodes":{
            "trigger":{"id":"trigger","type":"Pod","templateName":"trigger-sync","phase":"Failed","startedAt":at(1),"finishedAt":at(2),
                "outputs":{"parameters":[{"name":"airbyte-launch-evidence","value":rejected.to_string()}]}}
        }}),
    )?;
    wf.metadata.annotations.get_or_insert_default().insert(
        "insight.cyberfabric.com/airbyte-launch".into(),
        pending.to_string(),
    );
    let load = bronze::snapshot(&wf, at(1), &HashMap::new(), Some(at(2)));
    assert_eq!(load.reason.as_deref(), Some("airbyte_launch_rejected"));
    wf.data["status"]["nodes"]["trigger"]["outputs"] = json!({"exitCode":"42"});
    let load = bronze::snapshot(&wf, at(1), &HashMap::new(), Some(at(2)));
    assert_eq!(load.reason, None);
    assert_eq!(load.status, "unknown");
    Ok(())
}

#[test]
fn bronze_ignores_foreign_receipts() -> Result<()> {
    let mut wf = workflow(&json!({"phase":"Running","startedAt":at(1)}))?;
    wf.metadata.annotations.get_or_insert_default().insert(
        "insight.cyberfabric.com/airbyte-launch".into(),
        json!({
            "workflow_uid":"bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
            "workflow_started_at":at(1),"attempt":1,
            "connection":"11111111-1111-1111-1111-111111111111","outcome":"accepted","job_id":19
        })
        .to_string(),
    );
    let load = bronze::snapshot(&wf, at(1), &HashMap::new(), None);
    assert_eq!(load.job, None);
    assert_eq!(load.status, "starting");
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL"]
async fn record_missing_closes_absent_workflows_and_leaves_present_ones_open() -> Result<()> {
    use sea_orm::Database;
    use sea_orm_migration::MigratorTrait;

    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    crate::migration::Migrator::up(&db, None).await?;
    let mut cluster = crate::infra::cluster::Cluster::disabled();
    cluster.namespace = uuid::Uuid::new_v4().to_string();
    let state = AppState {
        cluster,
        db,
        ch: insight_clickhouse::Client::new(insight_clickhouse::Config::new(
            "http://127.0.0.1:1",
            "default",
        )),
        identity: insight_identity::IdentityClient::new("http://127.0.0.1:1")?,
        schedule_slots: tokio::sync::Semaphore::new(4),
        status_slots: tokio::sync::Semaphore::new(4),
        schedule_db_timeout: crate::domain::connector_schedules::DB_TIMEOUT,
        audit: insight_audit::Emitter::disabled("connectors"),
    };
    let http = insight_http_client::client_builder()?.build()?;
    let stand = &state.cluster.namespace;
    let wf = workflow(&json!({"phase":"Running","startedAt":at(1)}))?;
    let (mut current, _) = identity(&wf, at(2), false).context("workflow fixture")?;
    current.uid = uuid::Uuid::new_v4().to_string();
    current.stages.push(StageSnapshot::new("bronze", 1, at(1)));
    current.stages[0].status = "checking_start";
    store::save(&state.db, stand, &current, at(2)).await?;

    let present = current.uid.clone();
    current.uid = uuid::Uuid::new_v4().to_string();
    store::save(&state.db, stand, &current, at(2)).await?;
    let missing = current.uid;

    record_missing(&state, &http, &HashSet::from([present.clone()])).await?;
    let runs = crate::domain::run_history::history::runs(
        &state.db,
        stand,
        "jira",
        TEST_TENANT,
        Some("example"),
    )
    .await?;
    let active = runs
        .iter()
        .find(|run| run.sync_id == present)
        .context("present run")?;
    let closed = runs
        .iter()
        .find(|run| run.sync_id == missing)
        .context("missing run")?;
    assert_eq!(active.status, "checking_start");
    assert_eq!(closed.status, "cancelled");
    assert_eq!(closed.stages[0].status, "unknown");
    assert_eq!(
        closed.stages[0].reason.as_deref(),
        Some("workflow_not_found")
    );
    Ok(())
}

#[test]
fn airbyte_lookup_recovers_the_destination_memory_reason_without_poll_evidence() -> Result<()> {
    let connection = uuid::Uuid::new_v4();
    let response = json!({
        "job": {"id": 21, "configId": connection, "configType": "sync", "status": "failed"},
        "attempts": [
            {"attempt": {"id": 2, "failureSummary": {"failures": [
                {"failureOrigin": "source", "internalMessage": "Code: 241. Query memory limit exceeded"},
                {"failureOrigin": "destination", "internalMessage": "Code: 241. User memory limit exceeded. Total memory limit exceeded"}
            ]}}},
            {"attempt": {"id": 1, "failureSummary": {"failures": [
                {"failureOrigin": "destination", "internalMessage": "Code: 241. Query memory limit exceeded"}
            ]}}}
        ]
    });
    let mut load = StageSnapshot::new("bronze", 1, at(1));
    airbyte::parse_job(&response, 21, connection)?.apply(&mut load, Some(at(2)));
    assert_eq!(load.reason.as_deref(), Some("clickhouse_user_memory_limit"));
    Ok(())
}

#[test]
fn checks_report_dbt_errors_without_failing_the_workflow() -> Result<()> {
    for (code, expected) in [("0", "succeeded"), ("1", "failed")] {
        let workflow = workflow(&json!({
            "phase": "Succeeded",
            "startedAt": at(1),
            "finishedAt": at(3),
            "nodes": {"checks": {
                "id": "checks", "displayName": "connector-checks", "type": "Pod",
                "phase": "Succeeded", "startedAt": at(2), "finishedAt": at(3),
                "outputs": {"parameters": [{"name": "dbt-exit-code", "value": code}]}
            }}
        }))?;
        let (run, _) = identity(&workflow, at(3), false).context("expected ingestion pipeline")?;
        let attempts =
            nodes::transforms(&workflow.data["status"], &HashMap::new(), run.finished_at);
        assert_eq!(run.status, Some("succeeded"));
        assert_eq!(attempts[0].status, expected, "dbt exit {code}");
    }
    Ok(())
}

#[test]
fn the_argo_termination_reason_records_an_oom_after_pod_deletion() {
    let status = json!({"nodes":{"stage":{
        "id":"stage",
        "displayName":"identity-seed",
        "type":"Pod",
        "phase":"Failed",
        "startedAt":at(1),
        "finishedAt":at(2),
        "message":"main: OOMKilled (exit code 137)"
    }}});
    let attempts = nodes::transforms(&status, &HashMap::new(), Some(at(2)));
    assert_eq!(attempts[0].reason.as_deref(), Some("pod_oom"));
}

#[test]
fn legacy_bronze_uses_argo_phases_and_the_job_id_passed_to_poll() -> Result<()> {
    for (trigger, poll, expected, reason) in [
        ("Succeeded", Some("Succeeded"), "succeeded", None),
        (
            "Succeeded",
            Some("Failed"),
            "failed",
            Some("airbyte_job_failed"),
        ),
        ("Failed", None, "failed", Some("stage_failed")),
    ] {
        let mut status = json!({"startedAt":at(1),"finishedAt":at(3),"nodes":{
            "trigger":{"id":"trigger","type":"Pod","templateName":"trigger-sync",
                "phase":trigger,"startedAt":at(1),"finishedAt":at(2),
                "inputs":{"parameters":[{"name":"connection_id","value":"11111111-1111-1111-1111-111111111111"}]},
                "outputs": if trigger == "Succeeded" {json!({"result":"19"})} else {json!({"exitCode":"42"})}
            }
        }});
        if let Some(poll) = poll {
            status["nodes"]["poll"] = json!({"id":"poll","type":"Pod","templateName":"poll-job",
                "phase":poll,"startedAt":at(2),"finishedAt":at(3),
                "inputs":{"parameters":[{"name":"job_id","value":"19"}]}});
        }
        let wf = workflow(&status)?;
        let (load, lookup) = bronze::observation(&wf, at(1), &HashMap::new(), Some(at(3)));
        assert_eq!(load.status, expected, "trigger {trigger}, poll {poll:?}");
        assert_eq!(load.reason.as_deref(), reason);
        assert_eq!(load.job, poll.map(|_| 19));
        assert_eq!(lookup, poll.is_some());
        assert_eq!(
            load.finished_at,
            Some(if poll.is_some() { at(3) } else { at(2) })
        );
    }
    Ok(())
}

fn bronze_capacity_marker(
    execution: i64,
    attempt: u32,
    started: i64,
    ended: Option<i64>,
) -> String {
    json!({
        "workflow_uid": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "workflow_started_at": at(execution),
        "attempt": attempt,
        "started_at": at(started),
        "ended_at": ended.map(at),
    })
    .to_string()
}

fn bronze_launch_mark(execution: i64, attempt: u32, job_id: u64) -> Value {
    json!({
        "workflow_uid": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "workflow_started_at": at(execution),
        "attempt": attempt,
        "connection": "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
        "outcome": "accepted",
        "job_id": job_id,
    })
}

#[test]
fn an_unconfirmed_withdrawal_keeps_the_airbyte_job_visible() -> Result<()> {
    for terminated in [false, true] {
        let mut replay = CapacityReplay::new(at(1))?;
        replay.launch(1, Some(19), "accepted");
        let mut wait = replay.wait(2, 1, Some(19));
        wait["withdrawal_confirmed"] = json!(false);
        replay.annotate("capacity-wait", wait);
        if terminated {
            replay.wf.data["status"]["phase"] = json!("Failed");
            replay.wf.data["status"]["finishedAt"] = json!(at(3));
        }
        let (stage, lookup) = bronze::observation(
            &replay.wf,
            at(1),
            &HashMap::new(),
            terminated.then(|| at(3)),
        );
        assert!(lookup);
        assert_eq!(stage.job, Some(19));
        assert_eq!(
            stage.capacity_wait.and_then(|wait| wait.withdrawn_job),
            None
        );
    }
    Ok(())
}

#[test]
fn malformed_capacity_metadata_does_not_discard_the_wait_or_other_fields() -> Result<()> {
    let text = "é".repeat(501);
    for (field, invalid) in [
        ("blocked_by_sync", json!("true")),
        ("reason", json!(false)),
        ("withdrawn_job", json!(-1)),
        ("withdrawn_job", json!(0)),
        ("withdrawn_job", json!("19")),
        ("withdrawal_confirmed", json!("invalid")),
        ("episode_started_at", json!("invalid")),
        ("episode_started_at", json!(at(4))),
    ] {
        let mut wf = workflow(&json!({"phase":"Running", "startedAt":at(1)}))?;
        let mut mark: Value = serde_json::from_str(&bronze_capacity_marker(1, 2, 3, None))?;
        mark["holder"] = json!("example-tenant-connection");
        mark["blocked_by_sync"] = json!(true);
        mark["reason"] = json!(text);
        mark["withdrawn_job"] = json!(19);
        mark["withdrawal_confirmed"] = json!(true);
        mark["episode_started_at"] = json!(at(2));
        mark[field] = invalid;
        wf.metadata.annotations.get_or_insert_default().insert(
            "insight.cyberfabric.com/airbyte-capacity-wait".into(),
            mark.to_string(),
        );
        let stage = bronze::snapshot(&wf, at(1), &HashMap::new(), None);
        let wait = stage
            .wait
            .context("malformed metadata discarded the wait")?;
        assert_eq!(stage.status, "queued", "{field}");
        assert_eq!(wait.holder, None);
        assert_eq!(wait.blocked_by_sync, field != "blocked_by_sync");
        assert_eq!(
            wait.reason.map(|text| text.chars().count()),
            (field != "reason").then_some(500)
        );
        assert_eq!(
            wait.withdrawn_job.as_deref(),
            (!matches!(field, "withdrawn_job" | "withdrawal_confirmed")).then_some("19")
        );
        assert_eq!(
            wait.episode_started_at,
            (field != "episode_started_at").then_some(at(2))
        );
    }
    Ok(())
}

#[test]
fn a_never_started_airbyte_job_has_no_start() -> Result<()> {
    let connection = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb".parse()?;
    for started_at in [None, Some(0), Some(at(2).timestamp())] {
        let mut attempt = json!({"id": 0});
        if let Some(started_at) = started_at {
            attempt["startedAt"] = json!(started_at);
        }
        let response = json!({
            "job": {"id": 19, "configId": connection, "configType": "sync", "status": "running"},
            "attempts": [{"attempt": attempt}, {"attempt": {"id": 1, "startedAt": 0}}]
        });
        let mut stage = StageSnapshot::new("bronze", 1, at(1));
        airbyte::parse_job(&response, 19, connection)?.apply(&mut stage, None);
        let expected = started_at.filter(|at| *at > 0).map(|_| at(2));
        assert_eq!(stage.started_at, expected, "{started_at:?}");

        let evidence = json!({"job_id": 19, "status": "running", "started_at": started_at});
        let evidence = serde_json::from_value::<airbyte::PollEvidence>(evidence)?;
        evidence.apply(&mut stage, None);
        assert_eq!(stage.started_at, expected, "{started_at:?}");
    }
    Ok(())
}

struct CapacityReplay {
    wf: DynamicObject,
    start: DateTime<Utc>,
    native_job: Option<Value>,
}

impl CapacityReplay {
    fn new(start: DateTime<Utc>) -> Result<Self> {
        let mut wf = workflow(&json!({"phase": "Running", "startedAt": start}))?;
        wf.metadata.uid = Some(uuid::Uuid::new_v4().to_string());
        Ok(Self {
            wf,
            start,
            native_job: None,
        })
    }

    fn annotate(&mut self, key: &str, mut mark: Value) {
        mark["workflow_uid"] = json!(self.wf.metadata.uid);
        mark["workflow_started_at"] = json!(self.start);
        self.wf.metadata.annotations.get_or_insert_default().insert(
            format!("insight.cyberfabric.com/airbyte-{key}"),
            mark.to_string(),
        );
    }

    fn launch(&mut self, attempt: u32, job: Option<u64>, outcome: &str) {
        self.annotate(
            "launch",
            json!({
                "attempt": attempt, "job_id": job, "outcome": outcome,
                "connection": "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
                "previous_job": 0, "deadline": 30.0, "read_deadline": 35.0,
                "outcome_at": self.start
            }),
        );
    }

    fn wait(&mut self, attempt: u32, offset: i64, withdrawn: Option<u64>) -> Value {
        let mut mark = json!({
            "attempt": attempt,
            "started_at": self.start + chrono::Duration::minutes(offset),
            "episode_started_at": self.start,
            "blocked_by_sync": true,
            "reason": "Insufficient memory"
        });
        if let Some(job) = withdrawn {
            mark["withdrawn_job"] = json!(job);
            mark["withdrawal_confirmed"] = json!(true);
            mark["withdrawn_pod"] = json!("example-pod");
            mark["watched_pods"] = json!(["cccccccc-cccc-cccc-cccc-cccccccccccc"]);
            mark["probe_delay_seconds"] = json!(300);
            mark["next_probe_at"] = json!(self.start + chrono::Duration::minutes(offset + 5));
        }
        self.annotate("capacity-wait", mark.clone());
        mark
    }

    fn evidence(&mut self, job: u64, status: &str, started: Option<DateTime<Utc>>) {
        let started_at = started.map(|at| at.timestamp());
        let ended_at = (status != "running").then(|| self.start.timestamp() + 1_500);
        let records = if job == 19 { 7 } else { 42 };
        if matches!(status, "running" | "cancelled") {
            self.wf.data["status"]["nodes"]["poll"] = json!({
                "type": "Pod", "templateName": "poll-job", "startedAt": self.start
            });
            self.native_job = Some(json!({
                "job": {
                    "id": job, "status": status, "configType": "sync",
                    "configId": "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"
                },
                "attempts": [{"attempt": {
                    "id": 0, "startedAt": started_at, "endedAt": ended_at, "recordsSynced": records
                }}]
            }));
            return;
        }

        self.native_job = None;
        let evidence = json!({
            "job_id": job, "status": status, "started_at": started_at,
            "ended_at": ended_at, "records_reported": records
        });
        self.wf.data["status"]["nodes"]["poll"] = json!({
            "type": "Pod", "templateName": "poll-job", "startedAt": self.start,
            "outputs": {"parameters": [{"name": "airbyte-evidence", "value": evidence.to_string()}]}
        });
    }

    async fn save(
        &self,
        db: &sea_orm::DatabaseConnection,
        stand: &str,
        now: DateTime<Utc>,
        deleted: bool,
    ) -> Result<()> {
        let (mut run, _) = identity(&self.wf, now, deleted).context("missing Workflow identity")?;
        let (mut stage, lookup) =
            bronze::current_observation(&self.wf, run.created_at, &HashMap::new(), run.finished_at)
                .context("missing Bronze observation")?;
        if lookup {
            let job = stage.job.context("job lookup needs a job ID")?;
            let connection = stage
                .connection
                .as_deref()
                .context("missing connection")?
                .parse()?;
            let response = self
                .native_job
                .as_ref()
                .context("missing native Airbyte evidence")?;
            airbyte::parse_job(response, job, connection)?.apply(&mut stage, run.finished_at);
        }
        run.stages.push(stage);
        store::save(db, stand, &run, now).await?;
        Ok(())
    }
}

async fn replayed_bronze(
    db: &sea_orm::DatabaseConnection,
    stand: &str,
) -> Result<super::super::history::RunStage> {
    let runs = super::super::history::runs(db, stand, "jira", TEST_TENANT, Some("example")).await?;
    let served: Vec<super::super::history::Run> =
        serde_json::from_value(serde_json::to_value(runs)?)?;
    assert_eq!(served.len(), 1);
    let [stage] = served
        .into_iter()
        .next()
        .context("missing run")?
        .stages
        .try_into()
        .map_err(|stages: Vec<_>| {
            anyhow::anyhow!("expected one Bronze row, got {}", stages.len())
        })?;
    assert_eq!(stage.attempt, 1, "the Bronze ordinal stays the same");
    Ok(stage)
}

async fn replay_wait_detail(
    replay: &mut CapacityReplay,
    wait: &mut Value,
    db: &sea_orm::DatabaseConnection,
    stand: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let detail = wait.as_object_mut().context("invalid wait fixture")?;
    detail.insert("holder".into(), json!("example-tenant-connection"));
    for (blocked, reason) in [(true, Some("Insufficient CPU")), (false, None)] {
        detail.insert("blocked_by_sync".into(), json!(blocked));
        detail.insert("reason".into(), json!(reason));
        replay.annotate("capacity-wait", json!(detail));
        replay.save(db, stand, now, false).await?;
        let stage = replayed_bronze(db, stand).await?;
        assert_eq!(stage.waits.len(), 1);
        assert!(matches!(
            &stage.waits[0],
            RunStageWait::Placement(PlacementWait { blocked_by_sync, reason: detail, .. })
                if *blocked_by_sync == blocked && detail.as_deref() == reason
        ));
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL"]
async fn withdrawal_replaces_a_stale_job_and_keeps_each_resend_in_one_bronze_row() -> Result<()> {
    use sea_orm_migration::MigratorTrait;

    let db = sea_orm::Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    crate::migration::Migrator::up(&db, None).await?;
    let now =
        DateTime::from_timestamp(Utc::now().timestamp(), 0).context("missing current time")?;
    let start = now - chrono::Duration::minutes(30);
    for (prior_status, second_withdrawal) in [
        ("running", false),
        ("cancelled", false),
        ("cancelled", true),
    ] {
        let stand = uuid::Uuid::new_v4().to_string();
        let mut replay = CapacityReplay::new(start)?;
        replay.launch(1, Some(19), "accepted");
        replay.evidence(19, prior_status, Some(start));
        replay.save(&db, &stand, now, false).await?;
        let before_wait = replayed_bronze(&db, &stand).await?;
        assert_eq!(before_wait.airbyte_job_id.as_deref(), Some("19"));
        assert_eq!(
            before_wait.finished_at.is_some(),
            prior_status == "cancelled"
        );

        let mut wait = replay.wait(2, 5, Some(19));
        replay.save(&db, &stand, now, false).await?;
        let queued = serde_json::to_value(replayed_bronze(&db, &stand).await?)?;
        assert_eq!(queued["status"], "queued", "prior status: {prior_status}");
        for field in [
            "airbyte_job_id",
            "started_at",
            "finished_at",
            "duration_ms",
            "reason",
        ] {
            assert!(
                queued[field].is_null(),
                "old job retained {field}: {queued}"
            );
        }
        assert_eq!(
            queued["waits"],
            json!([{
                "kind": "placement", "started_at": start + chrono::Duration::minutes(5), "ended_at": null,
                "blocked_by_sync": true, "reason": "Insufficient memory",
                "withdrawn_job": "19", "episode_started_at": start
            }])
        );

        replay_wait_detail(&mut replay, &mut wait, &db, &stand, now).await?;

        wait["ended_at"] = json!(start + chrono::Duration::minutes(10));
        replay.annotate("capacity-wait", wait);
        replay.launch(2, Some(20), "accepted");
        replay.evidence(
            20,
            if second_withdrawal {
                "cancelled"
            } else {
                "succeeded"
            },
            Some(start + chrono::Duration::minutes(11)),
        );
        replay.save(&db, &stand, now, false).await?;
        let final_job = if second_withdrawal {
            let mut wait = replay.wait(3, 15, Some(20));
            replay.save(&db, &stand, now, false).await?;
            let queued = replayed_bronze(&db, &stand).await?;
            assert_eq!(queued.status, "queued");
            assert!(matches!(
                &queued.waits[1],
                RunStageWait::Placement(PlacementWait { withdrawn_job: Some(job), .. }) if job == "20"
            ));
            wait["ended_at"] = json!(start + chrono::Duration::minutes(20));
            replay.annotate("capacity-wait", wait);
            replay.launch(3, Some(21), "accepted");
            replay.evidence(21, "succeeded", Some(start + chrono::Duration::minutes(21)));
            replay.save(&db, &stand, now, false).await?;
            "21"
        } else {
            "20"
        };
        let stage = replayed_bronze(&db, &stand).await?;
        assert_eq!(stage.status, "succeeded");
        assert_eq!(stage.airbyte_job_id.as_deref(), Some(final_job));
        assert_eq!(
            stage.started_at,
            Some(start + chrono::Duration::minutes(if second_withdrawal { 21 } else { 11 }))
        );
        assert!(stage.reason.is_none());
        assert_eq!(stage.waits.len(), if second_withdrawal { 2 } else { 1 });
        assert!(stage.waits.iter().all(|wait| matches!(
            wait,
            RunStageWait::Placement(PlacementWait {
                ended_at: Some(_),
                ..
            })
        )));
        let runs =
            super::super::history::runs(&db, &stand, "jira", TEST_TENANT, Some("example")).await?;
        assert_eq!(runs[0].records_reported, Some(42));
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL"]
async fn abandoned_withdrawal_restores_the_original_job_and_removes_its_attribution() -> Result<()>
{
    use sea_orm_migration::MigratorTrait;

    let db = sea_orm::Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    crate::migration::Migrator::up(&db, None).await?;
    for outcome in ["succeeded", "failed"] {
        let stand = uuid::Uuid::new_v4().to_string();
        let mut replay = CapacityReplay::new(at(1))?;
        replay.launch(1, Some(19), "accepted");
        replay.evidence(19, "running", None);
        replay.save(&db, &stand, at(2), false).await?;
        let withdrawal = replay.wait(2, 10, Some(19));
        replay.save(&db, &stand, at(2), false).await?;

        replay.annotate(
            "capacity-wait",
            json!({
                "attempt": 1, "started_at": withdrawal["started_at"], "ended_at": at(2),
                "episode_started_at": at(1), "probe_delay_seconds": 300,
                "reason": "Insufficient memory", "holder": "example-main"
            }),
        );
        for status in ["running", outcome] {
            replay.evidence(19, status, Some(at(1)));
            replay.save(&db, &stand, at(2), false).await?;
            let stage = replayed_bronze(&db, &stand).await?;
            assert_eq!(
                stage.status,
                if status == "running" {
                    "loading"
                } else {
                    status
                }
            );
            assert_eq!(stage.airbyte_job_id.as_deref(), Some("19"));
            assert_eq!(stage.started_at, Some(at(1)));
            assert_eq!(stage.waits.len(), 1);
            assert!(matches!(
                stage.waits[0],
                RunStageWait::Placement(PlacementWait { ended_at: Some(end), withdrawn_job: None, .. }) if end == at(2)
            ));
            assert_eq!(
                stage.reason.as_deref(),
                (status == "failed").then_some("airbyte_job_failed")
            );
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL"]
async fn withdrawal_wait_closes_at_the_limit_or_when_the_workflow_disappears() -> Result<()> {
    use sea_orm_migration::MigratorTrait;

    let db = sea_orm::Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    crate::migration::Migrator::up(&db, None).await?;
    for event in ["capacity limit", "watch deletion", "missed deletion"] {
        let stand = uuid::Uuid::new_v4().to_string();
        let mut replay = CapacityReplay::new(at(1))?;
        replay.launch(1, Some(19), "accepted");
        replay.evidence(19, "running", None);
        replay.save(&db, &stand, at(2), false).await?;
        let mut wait = replay.wait(2, 5, Some(19));
        replay.save(&db, &stand, at(2), false).await?;

        if event == "capacity limit" {
            wait["ended_at"] = json!(at(7));
            replay.annotate("capacity-wait", wait);
            replay.launch(2, None, "capacity_wait_exceeded");
            replay.wf.data["status"] =
                json!({"startedAt": at(1), "phase": "Failed", "finishedAt": at(7)});
            replay.save(&db, &stand, at(7), false).await?;
        } else if event == "watch deletion" {
            replay.save(&db, &stand, at(7), true).await?;
        } else {
            let entries = store::unsettled(&db, &stand).await?;
            assert_eq!(entries.len(), 1);
            assert_eq!(
                entries[0].job(),
                None,
                "no Airbyte lookup for a withdrawn job"
            );
            store::close_missing(&db, &entries[0].sync_id, at(7), None).await?;
        }
        let stage = replayed_bronze(&db, &stand).await?;
        assert_eq!(stage.airbyte_job_id, None, "{event}");
        assert_eq!(stage.waits.len(), 1, "{event}");
        assert!(
            matches!(
                &stage.waits[0],
                RunStageWait::Placement(PlacementWait { ended_at: Some(end), withdrawn_job: Some(job), .. })
                    if *end == at(7) && job == "19"
            ),
            "{event}"
        );
        if event == "capacity limit" {
            assert_eq!(stage.status, "failed");
            assert_eq!(
                stage.reason.as_deref(),
                Some("airbyte_capacity_wait_exceeded")
            );
        }
    }
    Ok(())
}

#[test]
fn bronze_capacity_wait_is_a_placement_wait_for_the_current_execution_and_survives_six_hours()
-> Result<()> {
    let mut workflow = workflow(&json!({"phase":"Running", "startedAt":at(2)}))?;
    workflow.metadata.annotations = Some(
        [
            (
                "insight.cyberfabric.com/airbyte-capacity-wait".into(),
                bronze_capacity_marker(2, 2, 3, None),
            ),
            (
                "insight.cyberfabric.com/airbyte-launch".into(),
                bronze_launch_mark(1, 1, 19).to_string(),
            ),
        ]
        .into(),
    );

    let (mut run, _) = identity(&workflow, at(10), false).context("missing run")?;
    let stage = bronze::snapshot(&workflow, run.created_at, &HashMap::new(), None);
    assert_eq!(stage.attempt, 2);
    assert_eq!(stage.job, None);
    assert_eq!(stage.status, "queued");
    assert_eq!(stage.started_at, None);
    let wait = stage.wait.as_ref().context("missing placement wait")?;
    assert_eq!(wait.kind, WaitKind::Placement);
    assert_eq!(wait.started_at, at(3));
    run.stages.push(stage);
    assert!(timeout::expired(&run, at(10)).is_none());

    workflow.data["status"]["startedAt"] = json!(at(4));
    let next_execution = bronze::snapshot(&workflow, run.created_at, &HashMap::new(), None);
    assert!(next_execution.wait.is_none());
    assert_eq!(next_execution.job, None);
    Ok(())
}

#[test]
fn failed_workflow_closes_the_capacity_wait_and_keeps_its_failure() -> Result<()> {
    for (template, expected_reason) in [
        ("trigger-sync", "stage_failed"),
        ("poll-job", "stage_failed"),
        ("", "stage_failed"),
    ] {
        let mut status = json!({"phase":"Failed", "startedAt":at(1), "finishedAt":at(4)});
        if !template.is_empty() {
            status["nodes"] = json!({"load": {
                "type":"Pod", "templateName":template, "phase":"Failed",
                "startedAt":at(2), "finishedAt":at(3),
            }});
        }
        let mut workflow = workflow(&status)?;
        workflow
            .metadata
            .annotations
            .get_or_insert_default()
            .insert(
                "insight.cyberfabric.com/airbyte-capacity-wait".into(),
                bronze_capacity_marker(1, 1, 2, None),
            );
        let stage = bronze::snapshot(&workflow, at(1), &HashMap::new(), Some(at(4)));

        assert_eq!(
            (stage.status, stage.reason.as_deref()),
            ("failed", Some(expected_reason)),
            "{template}"
        );
        assert_eq!(
            stage.finished_at,
            Some(if template.is_empty() { at(4) } else { at(3) })
        );
        assert!(stage.wait.is_none());
        let wait = stage.capacity_wait.context("missing capacity wait")?;
        assert_eq!(
            (wait.kind, wait.started_at, wait.ended_at),
            (WaitKind::Placement, at(2), Some(at(4)))
        );
    }
    Ok(())
}

#[test]
fn poll_launch_receipt_recovers_a_relaunch_when_the_annotation_stays_pending() -> Result<()> {
    let old = bronze_launch_mark(1, 1, 19);
    let mut relaunch = bronze_launch_mark(2, 2, 20);
    relaunch["pod_request"] = json!({"cpu_millis":2500, "memory_bytes":5_368_709_120_u64});
    let mut pending = relaunch.clone();
    pending["outcome"] = json!("pending");
    pending["job_id"] = Value::Null;
    pending["pod_request"] = Value::Null;
    let mut wf = workflow(&json!({"phase":"Running", "startedAt":at(2), "nodes":{
        "trigger":{"type":"Pod", "templateName":"trigger-sync",
            "outputs":{"parameters":[{"name":"airbyte-launch-evidence","value":old.to_string()}]}},
        "poll":{"type":"Pod", "templateName":"poll-job",
            "outputs":{"parameters":[{"name":"airbyte-launch-evidence","value":relaunch.to_string()}]}}
    }}))?;
    wf.metadata.annotations.get_or_insert_default().insert(
        "insight.cyberfabric.com/airbyte-launch".into(),
        pending.to_string(),
    );
    let stage = bronze::snapshot(&wf, at(1), &HashMap::new(), None);

    assert_eq!((stage.attempt, stage.job), (2, Some(20)));
    assert_eq!(
        stage
            .actual_resources
            .and_then(|resources| resources.airbyte_cpu_millis),
        Some(2500)
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL"]
async fn history_records_the_next_execution_after_bronze_stops_without_a_launch_claim() -> Result<()>
{
    use sea_orm::Database;
    use sea_orm_migration::MigratorTrait;

    use crate::domain::run_history::history;
    use crate::migration::Migrator;

    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    Migrator::up(&db, None).await?;
    let stand = uuid::Uuid::new_v4().to_string();
    let mut workflow = workflow(&json!({"phase":"Failed", "startedAt":at(1), "finishedAt":at(3)}))?;
    workflow.metadata.uid = Some(uuid::Uuid::new_v4().to_string());
    let uid = workflow
        .metadata
        .uid
        .clone()
        .context("missing Workflow UID")?;
    let key = "insight.cyberfabric.com/airbyte-capacity-wait";

    for (execution, attempt, started, now) in [(1, 1, 2, 3), (4, 2, 5, 6)] {
        if execution > 1 {
            workflow.data["status"] = json!({"phase":"Running", "startedAt":at(execution)});
        }
        let mut wait: Value =
            serde_json::from_str(&bronze_capacity_marker(execution, attempt, started, None))?;
        wait["workflow_uid"] = json!(uid);
        workflow
            .metadata
            .annotations
            .get_or_insert_default()
            .insert(key.into(), wait.to_string());
        let (mut run, _) = identity(&workflow, at(now), false).context("missing run")?;
        run.stages = vec![bronze::snapshot(
            &workflow,
            run.created_at,
            &HashMap::new(),
            run.finished_at,
        )];
        store::save(&db, &stand, &run, at(now)).await?;
        store::save(&db, &stand, &run, at(now)).await?;
    }

    let result = history::runs(&db, &stand, "jira", TEST_TENANT, Some("example")).await?;
    assert_eq!(result[0].execution_started_at, at(4));
    assert_eq!(result[0].stages.len(), 2);
    let first = &result[0].stages[0];
    let retry = &result[0].stages[1];
    assert_eq!(
        (
            first.attempt,
            first.status.as_str(),
            first.reason.as_deref()
        ),
        (1, "failed", Some("stage_failed"))
    );
    assert_eq!(first.waits.len(), 1);
    assert!(matches!(
        first.waits[0],
        RunStageWait::Placement(PlacementWait { ended_at: Some(end), .. }) if end == at(3)
    ));
    assert_eq!(
        (
            retry.attempt,
            retry.status.as_str(),
            retry.airbyte_job_id.as_deref()
        ),
        (2, "wait_warning", None)
    );
    assert_eq!(retry.waits.len(), 1);
    assert!(matches!(
        retry.waits[0],
        RunStageWait::Placement(PlacementWait { started_at, ended_at: None, .. }) if started_at == at(5)
    ));
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL"]
async fn history_records_bronze_capacity_time_and_the_actual_pod_request_after_replay() -> Result<()>
{
    use sea_orm::Database;
    use sea_orm_migration::MigratorTrait;

    use crate::domain::run_history::history;
    use crate::migration::Migrator;

    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    Migrator::up(&db, None).await?;
    let stand = uuid::Uuid::new_v4().to_string();
    let uid = uuid::Uuid::new_v4().to_string();
    let own = |marker: String| marker.replace("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa", &uid);
    let mut workflow = workflow(&json!({"phase":"Running", "startedAt":at(1)}))?;
    workflow.metadata.uid = Some(uid.clone());
    workflow.data["spec"]["arguments"]["parameters"]
        .as_array_mut()
        .context("missing Workflow parameters")?
        .push(json!({"name":PARAMETER, "value":"{\"airbyte_cpu_millis\":1750}"}));
    let annotations = workflow.metadata.annotations.get_or_insert_default();
    let key = "insight.cyberfabric.com/airbyte-capacity-wait";
    annotations.insert(key.into(), own(bronze_capacity_marker(1, 1, 2, None)));
    let (mut run, _) = identity(&workflow, at(7), false).context("missing run")?;
    run.stages = vec![bronze::snapshot(
        &workflow,
        run.created_at,
        &HashMap::new(),
        None,
    )];
    observe_resources(&workflow, &mut run.stages);
    store::save(&db, &stand, &run, at(7)).await?;
    let result = history::runs(&db, &stand, "jira", TEST_TENANT, Some("example")).await?;
    assert_eq!(result[0].stages[0].status, "wait_warning");

    let annotations = workflow.metadata.annotations.get_or_insert_default();
    annotations.insert(key.into(), own(bronze_capacity_marker(1, 1, 2, Some(8))));
    let mut mark = bronze_launch_mark(1, 1, 20);
    mark["pod_request"] = json!({"cpu_millis":3575, "memory_bytes":5_368_709_120_u64});
    annotations.insert(
        "insight.cyberfabric.com/airbyte-launch".into(),
        own(mark.to_string()),
    );
    let evidence = json!({
        "job_id":20, "status":"succeeded", "started_at":at(9).timestamp(), "ended_at":at(10).timestamp(),
    });
    workflow.data["status"]["nodes"] = json!({"poll": {
        "templateName":"poll-job", "type":"Pod", "phase":"Succeeded", "finishedAt":at(10),
        "outputs":{"parameters":[{"name":"airbyte-evidence","value":evidence.to_string()}]},
    }});
    run.stages = vec![bronze::snapshot(
        &workflow,
        run.created_at,
        &HashMap::new(),
        None,
    )];
    observe_resources(&workflow, &mut run.stages);
    store::save(&db, &stand, &run, at(11)).await?;
    store::save(&db, &stand, &run, at(12)).await?;
    let result = history::runs(&db, &stand, "jira", TEST_TENANT, Some("example")).await?;
    let stage = &result[0].stages[0];
    assert_eq!(stage.waits.len(), 1);
    assert!(matches!(
        stage.waits[0],
        RunStageWait::Placement(PlacementWait { ended_at: Some(end), .. }) if end == at(8)
    ));
    assert_eq!(result[0].wait_ms, Some(6 * 60 * 60 * 1000));
    assert_eq!(result[0].load_ms, Some(60 * 60 * 1000));
    let recorded = stage.resources.as_ref().context("missing resources")?;
    assert_eq!(recorded.airbyte_cpu_millis, Some(3575));
    assert_eq!(recorded.airbyte_memory_bytes, Some(5 * 1024_u64.pow(3)));
    Ok(())
}

#[test]
fn bronze_attempt_one_is_scoped_to_each_workflow_execution() -> Result<()> {
    let mut wf = workflow(
        &json!({"phase":"Failed", "startedAt":at(1), "finishedAt":at(3), "nodes":{
            "resolve":{"type":"Pod", "templateName":"resolve-connection-by-name", "phase":"Failed",
                       "startedAt":at(1), "finishedAt":at(3)}
        }}),
    )?;
    let failed = bronze::snapshot(&wf, at(0), &HashMap::new(), Some(at(3)));
    assert_eq!(failed.attempt, 1);
    assert!(failed.capacity_wait.is_none() && failed.job.is_none());

    wf.data["status"] = json!({"phase":"Running", "startedAt":at(4)});
    let retry = bronze::snapshot(&wf, at(0), &HashMap::new(), None);
    assert_eq!(retry.attempt, 1);
    assert_ne!(retry.key(), failed.key());

    wf.metadata.annotations.get_or_insert_default().insert(
        "insight.cyberfabric.com/airbyte-capacity-wait".into(),
        bronze_capacity_marker(4, 1, 5, None),
    );
    let waiting = bronze::snapshot(&wf, at(0), &HashMap::new(), None);
    assert_eq!(waiting.key(), retry.key());
    assert_eq!(waiting.status, "queued");
    assert_eq!(
        waiting.wait.context("missing retry wait")?.started_at,
        at(5)
    );
    Ok(())
}

fn transform_retry_workflow() -> Result<DynamicObject> {
    let mut receipt = bronze_launch_mark(1, 1, 19);
    let uid = uuid::Uuid::new_v4();
    receipt["workflow_uid"] = json!(uid);
    let evidence = json!({
        "job_id":19, "status":"succeeded", "started_at":at(2).timestamp(),
        "ended_at":at(3).timestamp(), "records_reported":42,
    });
    let mut wf = workflow(&json!({
        "phase":"Failed", "startedAt":at(1), "finishedAt":at(5), "nodes":{
            "sync":{"id":"sync", "type":"Steps", "phase":"Succeeded", "startedAt":at(1), "finishedAt":at(3)},
            "trigger":{"id":"trigger", "type":"Pod", "templateName":"trigger-sync", "phase":"Succeeded",
                "startedAt":at(1), "finishedAt":at(2),
                "outputs":{"result":"19","parameters":[{"name":"airbyte-launch-evidence","value":receipt.to_string()}]}},
            "poll":{"id":"poll", "type":"Pod", "templateName":"poll-job", "phase":"Succeeded",
                "startedAt":at(2), "finishedAt":at(3),
                "inputs":{"parameters":[{"name":"job_id","value":"19"}]},
                "outputs":{"parameters":[{"name":"airbyte-evidence","value":evidence.to_string()}]}},
            "transform":{"id":"transform", "type":"Pod", "displayName":"transform-jira-staging",
                "phase":"Failed", "startedAt":at(4), "finishedAt":at(5)}
        }
    }))?;
    wf.metadata.uid = Some(uid.to_string());
    wf.metadata.annotations = Some(
        [(
            "insight.cyberfabric.com/airbyte-launch".into(),
            receipt.to_string(),
        )]
        .into(),
    );
    Ok(wf)
}

fn retry_transform(wf: &mut DynamicObject, finished_at: Option<DateTime<Utc>>) {
    let status = &mut wf.data["status"];
    let phase = if finished_at.is_some() {
        "Succeeded"
    } else {
        "Running"
    };
    status["phase"] = json!(phase);
    status["startedAt"] = json!(at(6));
    status["finishedAt"] = json!(finished_at);
    status["nodes"]["transform"]["phase"] = json!(phase);
    status["nodes"]["transform"]["startedAt"] = json!(at(6));
    status["nodes"]["transform"]["finishedAt"] = json!(finished_at);
}

#[test]
fn bronze_observation_ignores_the_retained_sync_on_a_transform_retry() -> Result<()> {
    let mut wf = transform_retry_workflow()?;
    let pods = HashMap::new();
    let (first, lookup) = bronze::current_observation(&wf, at(1), &pods, Some(at(5)))
        .context("missing the first Bronze execution")?;
    assert_eq!(
        (first.status, first.job, lookup),
        ("succeeded", Some(19), false)
    );

    for end in [None, Some(at(7))] {
        retry_transform(&mut wf, end);
        assert!(
            bronze::current_observation(&wf, at(1), &pods, end).is_none(),
            "transform retry ending at {end:?}"
        );
    }

    retry_transform(&mut wf, None);
    for template in ["trigger-sync", "poll-job"] {
        wf.data["status"]["nodes"]["new-bronze-step"] = json!({
            "type":"Pod", "templateName":template, "phase":"Running", "startedAt":at(6)
        });
        let (retry, _) = bronze::current_observation(&wf, at(1), &pods, None)
            .context("missing the retry Bronze execution")?;
        assert_ne!(retry.key(), first.key(), "{template}");
    }
    wf.data["status"]["nodes"]["new-bronze-step"] = Value::Null;
    let mut wait: Value = serde_json::from_str(&bronze_capacity_marker(6, 2, 7, None))?;
    wait["workflow_uid"] = json!(wf.metadata.uid);
    wf.metadata.annotations.get_or_insert_default().insert(
        "insight.cyberfabric.com/airbyte-capacity-wait".into(),
        wait.to_string(),
    );
    let (retry, _) = bronze::current_observation(&wf, at(1), &pods, None)
        .context("missing the retry capacity wait")?;
    assert_ne!(retry.key(), first.key());
    assert_eq!(retry.status, "queued");
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL"]
async fn history_keeps_the_succeeded_bronze_attempt_when_only_transform_retries() -> Result<()> {
    use sea_orm::Database;
    use sea_orm_migration::MigratorTrait;

    use crate::domain::run_history::history;
    use crate::migration::Migrator;

    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    Migrator::up(&db, None).await?;
    let stand = uuid::Uuid::new_v4().to_string();
    let initial = transform_retry_workflow()?;
    let pods = HashMap::new();
    let mut first = None;
    for (now, execution, end, retained) in [
        (5, 1, Some(at(5)), true),
        (6, 6, None, true),
        (6, 6, None, false),
        (7, 6, Some(at(7)), true),
    ] {
        let mut wf = initial.clone();
        if execution == 6 {
            retry_transform(&mut wf, end);
        }
        if !retained {
            let transform = wf.data["status"]["nodes"]["transform"].clone();
            wf.data["status"]["nodes"] = json!({"transform": transform});
            wf.metadata.annotations = None;
        }
        let (mut run, has_bronze) = identity(&wf, at(now), false).context("missing the run")?;
        assert!(has_bronze);
        run.stages = nodes::transforms(&wf.data["status"], &pods, run.finished_at);
        run.stages.extend(
            bronze::current_observation(&wf, run.created_at, &pods, run.finished_at)
                .map(|(stage, _)| stage),
        );
        store::save(&db, &stand, &run, at(now)).await?;

        let result = history::runs(&db, &stand, "jira", TEST_TENANT, Some("example")).await?;
        let run = &result[0];
        assert_eq!(run.execution_started_at, at(execution));
        let bronze: Vec<_> = run
            .stages
            .iter()
            .filter(|stage| stage.stage == "bronze")
            .collect();
        assert_eq!(
            bronze.len(),
            1,
            "Bronze count at execution {execution}, time {now}, retained nodes {retained}"
        );
        assert_eq!(bronze[0].status, "succeeded");
        assert_eq!(bronze[0].airbyte_job_id.as_deref(), Some("19"));
        let stored = serde_json::to_value(bronze[0])?;
        assert_eq!(first.get_or_insert_with(|| stored.clone()), &stored);
        assert_eq!(run.records_reported, Some(42));
        assert_eq!(run.load_ms, Some(3_600_000));
    }
    Ok(())
}

#[test]
fn bronze_retry_takes_the_job_only_from_the_new_launch_mark() -> Result<()> {
    let first = bronze_launch_mark(1, 1, 19);
    let mut wf = workflow(&json!({
        "phase":"Running", "startedAt":at(6), "nodes":{
            "trigger":{"id":"trigger", "type":"Pod", "templateName":"trigger-sync", "phase":"Succeeded",
                "startedAt":at(1), "finishedAt":at(2),
                "outputs":{"result":"19","parameters":[{"name":"airbyte-launch-evidence","value":first.to_string()}]}},
            "poll":{"id":"poll", "type":"Pod", "templateName":"poll-job", "phase":"Running",
                "startedAt":at(6), "inputs":{"parameters":[{"name":"job_id","value":"19"}]}}
        }
    }))?;
    wf.metadata.annotations.get_or_insert_default().insert(
        "insight.cyberfabric.com/airbyte-launch".into(),
        first.to_string(),
    );
    let pods = HashMap::new();
    let (load, lookup) = bronze::observation(&wf, at(1), &pods, None);
    assert_eq!((load.job, lookup, load.status), (None, false, "starting"));

    wf.data["status"]["nodes"]["poll"]["phase"] = json!("Failed");
    wf.data["status"]["nodes"]["poll"]["finishedAt"] = json!(at(7));
    let (failed, _) = bronze::observation(&wf, at(1), &pods, Some(at(7)));
    assert_eq!(
        (failed.job, failed.status, failed.reason.as_deref()),
        (None, "failed", Some("stage_failed"))
    );
    wf.data["status"]["nodes"]["poll"]["phase"] = json!("Running");
    wf.data["status"]["nodes"]["poll"]["finishedAt"] = Value::Null;

    for foreign in [
        bronze_launch_mark(1, 1, 19)
            .to_string()
            .replace("aaaaaaaa", "cccccccc"),
        json!({"workflow_uid":"aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa","outcome":"later"})
            .to_string(),
    ] {
        let mut other = wf.clone();
        other.data["status"]["nodes"]["trigger"]["outputs"]["parameters"][0]["value"] =
            json!(foreign);
        other.metadata.annotations.get_or_insert_default().insert(
            "insight.cyberfabric.com/airbyte-launch".into(),
            foreign.clone(),
        );
        let (load, lookup) = bronze::observation(&other, at(1), &pods, None);
        assert_eq!((load.job, lookup), (None, false), "{foreign}");
    }

    let relaunch = bronze_launch_mark(6, 2, 20);
    wf.metadata.annotations.get_or_insert_default().insert(
        "insight.cyberfabric.com/airbyte-launch".into(),
        relaunch.to_string(),
    );
    let (load, lookup) = bronze::observation(&wf, at(1), &pods, None);
    assert_eq!(
        (load.job, lookup, load.status, load.attempt),
        (Some(20), true, "loading", 2)
    );
    Ok(())
}

mod pod_history;

#[test]
fn an_oversized_airbyte_pod_is_a_terminal_bronze_failure() -> Result<()> {
    assert_terminal_bronze_failure("pod_too_large", "airbyte_pod_too_large")
}

#[test]
fn an_expired_capacity_wait_is_a_terminal_bronze_failure() -> Result<()> {
    assert_terminal_bronze_failure("capacity_wait_exceeded", "airbyte_capacity_wait_exceeded")
}

fn assert_terminal_bronze_failure(outcome: &str, reason: &str) -> Result<()> {
    let mut workflow = workflow(&json!({"startedAt": at(1)}))?;
    let mut mark = bronze_launch_mark(1, 1, 19);
    mark["job_id"] = Value::Null;
    mark["outcome"] = json!(outcome);
    mark["outcome_at"] = json!(at(2));
    workflow
        .metadata
        .annotations
        .get_or_insert_with(Default::default)
        .insert(
            "insight.cyberfabric.com/airbyte-launch".into(),
            mark.to_string(),
        );

    let (load, lookup) = bronze::observation(&workflow, at(1), &HashMap::new(), None);
    assert_eq!(
        (load.status, load.reason.as_deref()),
        ("failed", Some(reason))
    );
    assert_eq!(load.finished_at, Some(at(2)));
    assert!(!lookup);
    Ok(())
}
