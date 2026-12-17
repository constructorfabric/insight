use sea_orm::ConnectionTrait;

use super::*;
use crate::infra::cluster_stub::Scenario;

async fn put_pause(
    app: &axum::Router,
    history: &Mock,
    uri: &str,
    etag: Option<&str>,
    suspended: bool,
) -> Result<(StatusCode, Value), Box<dyn std::error::Error>> {
    if etag.is_some() {
        history.add(handlers::provide([configured_instance_record()]));
    }
    let response = app
        .clone()
        .oneshot(request("PUT", uri, etag, &json!({"suspended": suspended}))?)
        .await?;
    Ok((response.status(), body(response).await?))
}

#[tokio::test]
#[ignore = "requires a disposable INTEGRATION_TESTS_MARIADB_URL database"]
async fn a_manual_pause_persists_after_refusal_and_resumes_during_a_cutover() -> R {
    let Some(db) = connect_or_skip().await? else {
        return Ok(());
    };
    let _cutover = crate::test_support::CUTOVER_LOCK.write().await;
    let (connector, uri) = identity();
    let uri = format!("{uri}/suspension");
    let history = Mock::new();
    let h = harness_for_cluster(
        db.clone(),
        history.url(),
        context("user", &[])?,
        true,
        Scenario::Missing,
        &connector,
    )
    .await?;
    let initial = "\"suspend-0\"";
    let (status, _) = put_pause(&h.app, &history, &uri, None, true).await?;
    assert_eq!(status, StatusCode::PRECONDITION_REQUIRED);
    let (status, _) = put_pause(&h.app, &history, &uri, Some(initial), true).await?;
    assert_eq!(status, StatusCode::CONFLICT);
    let job = h.workflow.object().await;
    h.workflow.replace(job, Scenario::Refuse(403)).await;
    let (status, saved) = put_pause(&h.app, &history, &uri, Some(initial), true).await?;
    assert_eq!(status, StatusCode::ACCEPTED, "{saved}");
    assert_eq!(saved["suspension"]["manual"], true);
    assert_eq!(saved["suspension"]["pending"], true);
    assert_eq!(saved["live"]["suspended"], false);
    let etag = saved["suspension"]["etag"]
        .as_str()
        .ok_or("suspension.etag")?;
    assert_ne!(etag, initial);

    let (status, _) = put_pause(&h.app, &history, &uri, Some(initial), false).await?;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED);

    db.execute_unprepared(
        "INSERT INTO connector_cutover_pause (id, phase, generation) VALUES (1, 'active', UUID())",
    )
    .await?;
    let job = h.workflow.object().await;
    h.workflow.replace(job, Scenario::Accept).await;
    let during_cutover = put_pause(&h.app, &history, &uri, Some(etag), false).await;
    db.execute_unprepared("DELETE FROM connector_cutover_pause WHERE id = 1")
        .await?;
    let (status, resumed) = during_cutover?;
    assert_eq!(status, StatusCode::OK, "{resumed}");
    assert_eq!(resumed["suspension"]["manual"], false);
    assert_eq!(resumed["suspension"]["pending"], false);
    assert_eq!(
        resumed["instance_status"],
        json!({"state": "paused", "cause": "upgrade"})
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL and an isolated SCHEDULE_TEST_KUBE_NAMESPACE"]
async fn manual_pause_api_changes_a_real_cronworkflow() -> R {
    use kube::api::{Api, ApiResource, DeleteParams, DynamicObject, GroupVersionKind, PostParams};

    let _cutover = crate::test_support::CUTOVER_LOCK.read().await;
    let Ok(namespace) = std::env::var("SCHEDULE_TEST_KUBE_NAMESPACE") else {
        return Ok(());
    };
    let Some(db) = connect_or_skip().await? else {
        return Ok(());
    };
    let (connector, uri) = identity();
    let uri = format!("{uri}/suspension");
    let history = Mock::new();
    let client = kube::Client::try_default().await?;
    let cluster = crate::infra::cluster::Cluster::new(client.clone(), &namespace);
    let stub =
        crate::infra::cluster_stub::Stub::start(Scenario::Accept, &connector, "main").await?;
    let mut job: DynamicObject = serde_json::from_value(stub.object().await)?;
    job.metadata.namespace = Some(namespace.clone());
    job.metadata.uid = None;
    job.metadata.resource_version = None;
    job.metadata.generation = None;
    job.data["spec"]["schedules"] = json!(["0 0 29 2 *"]);
    job.data["spec"]["workflowSpec"]["entrypoint"] = json!("hold");
    job.data["spec"]["workflowSpec"]["templates"] = json!([{"name": "hold", "suspend": {}}]);
    let h = harness_with_client(
        db,
        history.url(),
        context("user", &[])?,
        true,
        stub,
        cluster,
    )
    .await?;
    let resource = ApiResource::from_gvk(&GroupVersionKind::gvk(
        "argoproj.io",
        "v1alpha1",
        "CronWorkflow",
    ));
    let jobs: Api<DynamicObject> = Api::namespaced_with(client, &namespace, &resource);
    let name = job
        .metadata
        .name
        .clone()
        .ok_or("CronWorkflow name missing")?;
    jobs.create(&PostParams::default(), &job).await?;
    let result: R = async {
        let (status, paused) =
            put_pause(&h.app, &history, &uri, Some("\"suspend-0\""), true).await?;
        if status != StatusCode::OK || paused["suspension"]["manual"] != true {
            return Err(format!("Pause returned {status}: {paused}").into());
        }
        let observed = jobs.get(&name).await?;
        if observed.data["spec"]["suspend"] != true {
            return Err("CronWorkflow did not pause".into());
        }
        let etag = paused["suspension"]["etag"]
            .as_str()
            .ok_or("suspension.etag")?;
        let (status, resumed) = put_pause(&h.app, &history, &uri, Some(etag), false).await?;
        if status != StatusCode::OK || resumed["suspension"]["manual"] != false {
            return Err(format!("Resume returned {status}: {resumed}").into());
        }
        let observed = jobs.get(&name).await?;
        if observed.data["spec"]["suspend"] != false {
            return Err("CronWorkflow did not resume".into());
        }
        Ok(())
    }
    .await;
    jobs.delete(&name, &DeleteParams::default()).await?;
    result
}

#[tokio::test]
#[ignore = "requires a disposable INTEGRATION_TESTS_MARIADB_URL database"]
async fn the_pauses_of_a_tenant_give_each_instance_its_own_causes() -> R {
    use crate::domain::connector_status::PauseCause::{Admin, Operator, Upgrade};

    let Some(db) = connect_or_skip().await? else {
        return Ok(());
    };
    let _cutover = crate::test_support::CUTOVER_LOCK.write().await;
    let (manual, legacy) = (
        crate::test_support::connector_name(),
        crate::test_support::connector_name(),
    );
    let neighbour = Uuid::from_u128(0xb000_0000_0000_4000_8000_0000_0000_0002);
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DbBackend::MySql,
        "INSERT INTO connector_suspensions
             (insight_tenant_id, connector, source_id, manual_paused, legacy_paused)
         VALUES (?, ?, 'main', TRUE, FALSE), (?, ?, 'main', FALSE, TRUE), (?, ?, 'other', TRUE, FALSE)",
        [
            TENANT.id().into(),
            manual.clone().into(),
            TENANT.id().into(),
            legacy.clone().into(),
            neighbour.into(),
            manual.clone().into(),
        ],
    ))
    .await?;
    let mut cluster = crate::infra::cluster::Cluster::disabled();

    let pauses = crate::domain::connector_schedules::pauses(&db, &cluster, TENANT).await?;
    assert_eq!(pauses.of(&manual, "main"), [Admin]);
    assert_eq!(pauses.of(&legacy, "main"), [Operator]);
    assert_eq!(pauses.of(&manual, "other"), []);

    cluster.suspended_tenants = std::sync::Arc::new([TENANT.id()].into_iter().collect());
    let pauses = crate::domain::connector_schedules::pauses(&db, &cluster, TENANT).await?;
    assert_eq!(pauses.of(&manual, "main"), [Operator, Admin]);
    assert_eq!(pauses.of(&manual, "other"), [Operator]);

    db.execute_unprepared(
        "INSERT INTO connector_cutover_pause (id, phase, generation) VALUES (1, 'active', UUID())",
    )
    .await?;
    let during_cutover = crate::domain::connector_schedules::pauses(
        &db,
        &crate::infra::cluster::Cluster::disabled(),
        TENANT,
    )
    .await;
    db.execute_unprepared("DELETE FROM connector_cutover_pause WHERE id = 1")
        .await?;
    let during_cutover = during_cutover?;
    assert_eq!(during_cutover.of(&manual, "main"), [Upgrade, Admin]);
    assert_eq!(during_cutover.of(&manual, "other"), [Upgrade]);
    Ok(())
}

fn secret(connector: &str, saved_at: chrono::DateTime<chrono::Utc>) -> Value {
    json!({
        "apiVersion": "v1", "kind": "Secret",
        "metadata": {
            "name": format!("insight-{connector}-main"),
            "labels": {
                "app.kubernetes.io/part-of": "insight",
                "insight.cyberfabric.com/tenant": TENANT.to_string()
            },
            "annotations": {
                "insight.cyberfabric.com/connector": connector,
                "insight.cyberfabric.com/source-id": "main",
                "insight.cyberfabric.com/updated-at": saved_at.to_rfc3339()
            }
        },
        "data": {}
    })
}

#[tokio::test]
#[ignore = "requires a disposable INTEGRATION_TESTS_MARIADB_URL database"]
async fn a_resume_lifts_the_admin_pause_whatever_the_status_shows() -> R {
    let Some(db) = connect_or_skip().await? else {
        return Ok(());
    };
    let _cutover = crate::test_support::CUTOVER_LOCK.read().await;
    let now = chrono::Utc::now();
    let hours_ago = now - chrono::TimeDelta::hours(2);
    let cases = [
        ("checking", Some(now), false, json!({"state": "checking"})),
        (
            "failing",
            Some(hours_ago),
            false,
            json!({"state": "failing", "reason": "The connection check did not run. Insight keeps trying. If this lasts, ask your operator."}),
        ),
        (
            "operator",
            None,
            true,
            json!({"state": "paused", "cause": "operator"}),
        ),
    ];
    for (case, saved_at, suspended_tenant, shown) in cases {
        let (connector, uri) = identity();
        let uri = format!("{uri}/suspension");
        let history = Mock::new();
        let stub =
            crate::infra::cluster_stub::Stub::start(Scenario::Accept, &connector, "main").await?;
        let mut cluster = stub.cluster.clone();
        if suspended_tenant {
            cluster.suspended_tenants = std::sync::Arc::new([TENANT.id()].into_iter().collect());
        }
        let secrets = crate::infra::instance_stub::InstanceStub::start().await?;
        if let Some(saved_at) = saved_at {
            secrets.put_secret(secret(&connector, saved_at)).await;
        }
        let ctx = context("user", &[])?;
        let h = harness_with_client(db.clone(), history.url(), ctx.clone(), true, stub, cluster)
            .await?;
        let app = router_with_store(
            std::sync::Arc::clone(&h.state),
            ctx,
            Some(std::sync::Arc::new(secrets.store())),
        )?;

        let (status, paused) = put_pause(&app, &history, &uri, Some("\"suspend-0\""), true).await?;
        assert_eq!(status, StatusCode::OK, "{case}: {paused}");
        assert_eq!(paused["instance_status"], shown, "{case}: {paused}");
        assert_eq!(paused["actions"], json!(["resume"]), "{case}: {paused}");
        let etag = paused["suspension"]["etag"]
            .as_str()
            .ok_or("suspension.etag")?;
        let (status, resumed) = put_pause(&app, &history, &uri, Some(etag), false).await?;

        assert_eq!(status, StatusCode::OK, "{case}: {resumed}");
        assert_eq!(resumed["suspension"]["manual"], false, "{case}: {resumed}");
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires a disposable INTEGRATION_TESTS_MARIADB_URL database"]
async fn a_resume_without_an_admin_pause_is_refused() -> R {
    let Some(db) = connect_or_skip().await? else {
        return Ok(());
    };
    let _cutover = crate::test_support::CUTOVER_LOCK.read().await;
    let (connector, uri) = identity();
    let uri = format!("{uri}/suspension");
    let history = Mock::new();
    let h = harness_for_cluster(
        db,
        history.url(),
        context("user", &[])?,
        true,
        Scenario::Accept,
        &connector,
    )
    .await?;

    let (status, refused) = put_pause(&h.app, &history, &uri, Some("\"suspend-0\""), false).await?;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(
        refused["detail"], "The schedule has no pause that an admin started.",
        "{refused}"
    );
    Ok(())
}
