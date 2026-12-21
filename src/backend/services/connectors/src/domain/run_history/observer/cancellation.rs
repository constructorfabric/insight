use std::time::Duration;

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, TimeDelta, Utc};
use kube::{
    Api,
    api::{DynamicObject, Patch, PatchParams},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{airbyte, bronze};
use crate::{
    api::AppState,
    domain::run_history::{RunSnapshot, StageSnapshot},
};

const ANNOTATION: &str = "insight.cyberfabric.com/sync-cancel";
const TIMEOUT: Duration = Duration::from_secs(5);
const STOP_CONFIRMATION_LIMIT: TimeDelta = TimeDelta::minutes(10);

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Request {
    uid: String,
    execution: DateTime<Utc>,
    requested_at: DateTime<Utc>,
    terminating: bool,
    #[serde(default)]
    before_start: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    timed_out: bool,
}

pub(crate) fn requested(workflow: &DynamicObject, run: &RunSnapshot) -> Option<Request> {
    let raw = workflow.metadata.annotations.as_ref()?.get(ANNOTATION)?;
    let request: Request = serde_json::from_str(raw).ok()?;
    let matching_execution = request.execution == run.execution
        || (request.before_start && workflow.data["spec"]["shutdown"] == "Terminate");
    (request.uid == run.uid && matching_execution).then_some(request)
}

pub(crate) fn request_patch(workflow: &DynamicObject, run: &RunSnapshot) -> Option<Value> {
    let before_start = workflow.data["status"]["startedAt"].is_null();
    let request = Request {
        uid: run.uid.clone(),
        execution: run.execution,
        requested_at: Utc::now(),
        terminating: before_start,
        before_start,
        timed_out: false,
    };
    patch(workflow, &request)
}

fn patch(workflow: &DynamicObject, request: &Request) -> Option<Value> {
    let spec = if request.terminating {
        json!({"shutdown": "Terminate", "suspend": false, "activeDeadlineSeconds": 0})
    } else {
        json!({"suspend": true})
    };
    Some(json!({
        "metadata": {
            "uid": workflow.metadata.uid.as_deref()?,
            "resourceVersion": workflow.metadata.resource_version.as_deref()?,
            "annotations": {ANNOTATION: serde_json::to_string(request).ok()?}
        },
        "spec": spec,
    }))
}

pub(super) async fn reconcile(
    state: &AppState,
    api: &Api<DynamicObject>,
    http: &reqwest::Client,
    workflow: &DynamicObject,
    run: &mut RunSnapshot,
    now: DateTime<Utc>,
) -> Result<()> {
    let Some(mut request) = requested(workflow, run) else {
        return Ok(());
    };
    if request.terminating && run.finished_at.is_some() {
        finish(run, &request);
        return Ok(());
    }

    run.status = Some("cancelling");
    run.finished_at = None;
    if request.terminating {
        return Ok(());
    }

    request.timed_out = now - request.requested_at >= STOP_CONFIRMATION_LIMIT;
    if !request.timed_out && !settle_airbyte(state, http, workflow, run).await? {
        return Ok(());
    }
    request.terminating = true;
    let data = patch(workflow, &request).context("Missing sync workflow version")?;
    tokio::time::timeout(
        TIMEOUT,
        api.patch(&run.name, &PatchParams::default(), &Patch::Merge(data)),
    )
    .await??;
    if request.timed_out {
        tracing::warn!(workflow = %run.name, "Airbyte stop confirmation timed out. Terminating sync.");
    }
    Ok(())
}

fn finish(run: &mut RunSnapshot, request: &Request) {
    if matches!(run.status, Some("succeeded" | "coalesced"))
        || run.ready_at().is_some()
        || (!request.timed_out
            && run
                .finished_at
                .is_some_and(|at| at.timestamp() < request.requested_at.timestamp()))
    {
        return;
    }
    run.status = Some(if request.timed_out {
        "failed"
    } else {
        "cancelled"
    });
    for stage in &mut run.stages {
        if stage
            .finished_at
            .is_none_or(|at| at.timestamp() >= request.requested_at.timestamp())
            && !matches!(stage.status, "succeeded" | "cancelled")
        {
            stage.status = "cancelled";
            stage.reason = None;
            stage.finished_at = run.finished_at;
        }
    }
    if request.timed_out {
        let mut fallback = StageSnapshot::new("bronze", 1, run.created_at);
        let stage = run
            .stages
            .iter_mut()
            .rfind(|stage| stage.stage == "bronze")
            .unwrap_or(&mut fallback);
        stage.status = "failed";
        stage.reason = Some("airbyte_cancellation_timeout".into());
        stage.finished_at = run.finished_at;
        if fallback.finished_at.is_some() {
            run.stages.push(fallback);
        }
    }
}

async fn settle_airbyte(
    state: &AppState,
    http: &reqwest::Client,
    workflow: &DynamicObject,
    run: &RunSnapshot,
) -> Result<bool> {
    if let Some(claim) = bronze::pending_cancellation_claim(workflow, run) {
        let job = airbyte::new_job(state, http, claim.connection, claim.previous_job).await?;
        ensure!(job.is_none(), "Awaiting a confirmed Airbyte launch receipt");
        return Ok(observed_after_deadline(claim.deadline));
    }
    let Some((load, job)) = run.stages.iter().find_map(|load| {
        (load.stage == "bronze")
            .then_some(load)
            .and_then(|load| load.job.map(|job| (load, job)))
    }) else {
        return Ok(true);
    };
    if load.status == "succeeded" && load.finished_at.is_some() {
        return Ok(true);
    }
    let connection = load
        .connection
        .as_deref()
        .context("Missing Airbyte connection")?
        .parse()?;
    ensure!(job > 0, "Invalid Airbyte job ID");
    airbyte::stop_job(state, http, job, connection).await
}

fn observed_after_deadline(deadline: f64) -> bool {
    let now = Utc::now();
    Duration::try_from_secs_f64(deadline).is_ok_and(|deadline| {
        u64::try_from(now.timestamp_millis())
            .is_ok_and(|millis| Duration::from_millis(millis) > deadline + TIMEOUT)
    })
}

#[cfg(test)]
mod tests {
    use super::{super::identify, *};

    fn fixture() -> Result<DynamicObject> {
        Ok(serde_json::from_value(json!({
            "apiVersion":"argoproj.io/v1alpha1",
            "kind":"Workflow",
            "metadata":{
                "name":"example-sync",
                "namespace":"example",
                "uid":"00000000-0000-4000-8000-000000000001",
                "resourceVersion":"17",
                "creationTimestamp":"2026-01-15T12:00:00Z"
            },
            "spec":{
                "workflowTemplateRef":{"name":"ingestion-pipeline"},
                "arguments":{"parameters":[
                    {"name":"connection_name","value":"example-main-10000000-0000-4000-8000-000000000001-conn"},
                    {"name":"data_source","value":"example"},
                    {"name":"insight_source_id","value":"main"}
                ]}
            },
            "status":{"startedAt":"2026-01-15T12:00:03Z","phase":"Running"}
        }))?)
    }

    fn attach_request(workflow: &mut DynamicObject, data: &Value) -> Result<()> {
        let marker = data["metadata"]["annotations"][ANNOTATION]
            .as_str()
            .context("missing request marker")?;
        workflow
            .metadata
            .annotations
            .get_or_insert_default()
            .insert(ANNOTATION.into(), marker.into());
        Ok(())
    }

    #[test]
    fn cancellation_fences_the_workflow_uid_version_and_execution() -> Result<()> {
        let mut workflow = fixture()?;
        let run = identify(&workflow).context("missing run")?;
        let patch = request_patch(&workflow, &run).context("missing patch")?;
        assert_eq!(patch["metadata"]["resourceVersion"], "17");
        assert_eq!(
            patch["metadata"]["uid"],
            "00000000-0000-4000-8000-000000000001"
        );
        assert_eq!(patch["spec"]["suspend"], true);
        attach_request(&mut workflow, &patch)?;
        assert!(requested(&workflow, &run).is_some());
        workflow.data["status"]["startedAt"] = json!("2026-01-15T12:01:00Z");
        let retry = identify(&workflow).context("missing retry")?;
        assert!(requested(&workflow, &retry).is_none());
        Ok(())
    }
    #[test]
    fn a_queued_cancellation_terminates_without_a_start_timestamp() -> Result<()> {
        let mut workflow = fixture()?;
        workflow.data["status"] = json!({});
        let run = identify(&workflow).context("missing queued run")?;
        let patch = request_patch(&workflow, &run).context("missing patch")?;
        assert_eq!(patch["spec"]["shutdown"], "Terminate");
        assert_eq!(patch["spec"]["suspend"], false);

        attach_request(&mut workflow, &patch)?;
        workflow.data["spec"]["shutdown"] = json!("Terminate");
        workflow.data["status"]["startedAt"] = json!("2026-01-15T12:00:10Z");
        let started = identify(&workflow).context("missing started run")?;
        assert!(requested(&workflow, &started).is_some());
        Ok(())
    }
    fn with_trigger_receipt(
        workflow: &mut DynamicObject,
        run: &RunSnapshot,
        connection: &str,
    ) -> String {
        let pending = json!({
            "workflow_uid": run.uid,
            "workflow_started_at": run.execution,
            "attempt": 1,
            "connection": connection,
            "outcome": "pending",
            "previous_job": 50,
            "deadline": 1_799_000_000_f64,
        });
        let mut accepted = pending.clone();
        accepted["outcome"] = json!("accepted");
        accepted["job_id"] = json!(51);
        workflow.data["status"]["nodes"] = json!({
            "trigger": {
                "type": "Pod",
                "templateName": "trigger-sync",
                "startedAt": "2026-01-15T12:00:04Z",
                "outputs": {"parameters": [
                    {"name":"airbyte-launch-evidence","value":accepted.to_string()}
                ]}
            }
        });
        pending.to_string()
    }

    #[tokio::test]
    async fn cancellation_waits_for_exact_airbyte_job_confirmation_within_the_limit() -> Result<()>
    {
        use crate::infra::{cluster::Cluster, identity::IdentityClient};
        use axum::{
            Json, Router,
            routing::{get, patch, post},
        };
        use sea_orm::{DatabaseBackend, MockDatabase};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        use tokio::{net::TcpListener, sync::Mutex};

        let connection = "10000000-0000-4000-8000-000000000001";
        let stopped = Arc::new(AtomicBool::new(false));
        let confirmed = Arc::clone(&stopped);
        let patches = Arc::new(Mutex::new(Vec::new()));
        let sent = Arc::clone(&patches);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", listener.local_addr()?);
        let routes = Router::new()
            .route("/api/v1/namespaces/example/secrets/airbyte-test", get(|| async {
                Json(json!({"apiVersion":"v1","kind":"Secret","data":{"id":"ZXhhbXBsZQ==","secret":"ZXhhbXBsZQ=="}}))
            }))
            .route("/api/v1/applications/token", post(|| async { Json(json!({"access_token":"example"})) }))
            .route("/api/v1/jobs/get", post(move |Json(body): Json<Value>| {
                let confirmed = Arc::clone(&confirmed);
                async move {
                    assert_eq!(body["id"], 51);
                    let status = if confirmed.load(Ordering::Relaxed) { "cancelled" } else { "running" };
                    Json(json!({"job":{"id":51,"configId":connection,"configType":"sync","status":status}}))
                }
            }))
            .route("/api/v1/jobs/cancel", post(|Json(body): Json<Value>| async move {
                assert_eq!(body["id"], 51);
                Json(json!({}))
            }))
            .route("/apis/argoproj.io/v1alpha1/namespaces/example/workflows/example-sync", patch(move |Json(body): Json<Value>| {
                let sent = Arc::clone(&sent);
                async move {
                    sent.lock().await.push(body);
                    Json(json!({"apiVersion":"argoproj.io/v1alpha1","kind":"Workflow","metadata":{"name":"example-sync"}}))
                }
            }));
        let server = tokio::spawn(async move { axum::serve(listener, routes).await });
        let config = kube::Config::new(url.parse()?);
        let mut cluster = Cluster::new(kube::Client::try_from(config)?, "example");
        cluster.airbyte_namespace = "example".into();
        cluster.airbyte_reader = crate::config::AirbyteReader {
            url,
            secret: "airbyte-test".into(),
            client_id_key: "id".into(),
            client_secret_key: "secret".into(),
        };
        let state = AppState {
            db: MockDatabase::new(DatabaseBackend::MySql).into_connection(),
            ch: insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                "http://127.0.0.1:9",
                "example",
            )),
            identity: IdentityClient::new("")?,
            cluster,
            schedule_slots: tokio::sync::Semaphore::new(1),
            status_slots: tokio::sync::Semaphore::new(4),
            schedule_db_timeout: crate::domain::connector_schedules::DB_TIMEOUT,
            ingestion_read_slots: tokio::sync::Semaphore::new(1),
            audit: insight_audit::Emitter::disabled("connectors"),
        };
        let api = super::super::workflow_api(&state.cluster).context("missing workflow API")?;
        let http = insight_http_client::client_builder()?.build()?;
        let mut workflow = fixture()?;
        let mut run = identify(&workflow).context("missing run")?;
        let pending = with_trigger_receipt(&mut workflow, &run, connection);
        workflow.metadata.annotations =
            Some([("insight.cyberfabric.com/airbyte-launch".into(), pending)].into());
        let (load, _) = bronze::observation(
            &workflow,
            run.created_at,
            &std::collections::HashMap::new(),
            None,
        );
        assert_eq!(load.job, Some(51));
        run.stages.push(load);
        let request = request_patch(&workflow, &run).context("missing cancellation patch")?;
        attach_request(&mut workflow, &request)?;

        let started_waiting = requested(&workflow, &run)
            .context("missing request")?
            .requested_at;
        reconcile(&state, &api, &http, &workflow, &mut run, started_waiting).await?;
        assert_eq!(run.status, Some("cancelling"));
        assert!(patches.lock().await.is_empty());

        stopped.store(true, Ordering::Relaxed);
        reconcile(&state, &api, &http, &workflow, &mut run, started_waiting).await?;
        assert_eq!(patches.lock().await.len(), 1);

        stopped.store(false, Ordering::Relaxed);
        let deadline = started_waiting + STOP_CONFIRMATION_LIMIT;
        reconcile(&state, &api, &http, &workflow, &mut run, deadline).await?;
        verify_time_limit(&mut workflow, &patches.lock().await, deadline)?;
        server.abort();
        Ok(())
    }

    fn verify_time_limit(
        workflow: &mut DynamicObject,
        patches: &[Value],
        deadline: DateTime<Utc>,
    ) -> Result<()> {
        let [confirmed, expired] = patches else {
            anyhow::bail!("Expected one confirmed stop and one expired stop");
        };
        for patch in patches {
            assert_eq!(patch["spec"]["shutdown"], "Terminate");
            assert_eq!(patch["spec"]["suspend"], false);
            assert_eq!(patch["metadata"]["resourceVersion"], "17");
        }
        let parse_marker = |patch: &Value| -> Result<Request> {
            Ok(serde_json::from_str(
                patch["metadata"]["annotations"][ANNOTATION]
                    .as_str()
                    .context("missing request marker")?,
            )?)
        };
        assert!(!parse_marker(confirmed)?.timed_out);
        let request = parse_marker(expired)?;
        assert!(request.timed_out);
        assert!(request.terminating);
        assert_eq!(request.requested_at + STOP_CONFIRMATION_LIMIT, deadline);

        attach_request(workflow, expired)?;
        workflow.data["status"]["phase"] = json!("Failed");
        workflow.data["status"]["finishedAt"] = json!(deadline);
        let mut finished = identify(workflow).context("missing terminated run")?;
        let request =
            requested(workflow, &finished).context("missing timeout marker after termination")?;
        finish(&mut finished, &request);
        assert_eq!(finished.status, Some("failed"));
        let [stage] = finished.stages.as_slice() else {
            anyhow::bail!("Expected a Bronze stage to carry the outcome");
        };
        assert_eq!(stage.stage, "bronze");
        assert_eq!(stage.status, "failed");
        assert_eq!(
            stage.reason.as_deref(),
            Some("airbyte_cancellation_timeout")
        );
        assert_eq!(stage.finished_at, Some(deadline));
        Ok(())
    }
}
