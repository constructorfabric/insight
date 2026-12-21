use sea_orm::Database;
use sea_orm_migration::MigratorTrait;

use super::*;
use crate::domain::run_history::{RunSnapshot, StageSnapshot, TEST_TENANT, history, store};

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_CLICKHOUSE_URL and INTEGRATION_TESTS_MARIADB_URL"]
async fn query_log_distinguishes_memory_and_query_errors_by_pod_tag() -> Result<()> {
    let app = fixture_state().await?;
    let now = Utc::now();
    let since = now - chrono::Duration::seconds(1);
    let uid = uuid::Uuid::new_v4().to_string();
    let tag_prefix = format!("insight:sync={uid}:stage=transform-staging");
    let cases = [
        (
            241,
            "Query memory limit exceeded",
            "clickhouse_memory_limit",
        ),
        (
            241,
            "(total) memory limit exceeded",
            "clickhouse_server_memory_pressure",
        ),
        (
            241,
            "Memory limit (for user) exceeded",
            "clickhouse_user_memory_limit",
        ),
        (
            47,
            "Fixture query error",
            "clickhouse_query_error:47:UNKNOWN_IDENTIFIER",
        ),
        (47, "Fixture query error", "pod_oom"),
    ];
    let mut stages = Vec::new();
    for (ordinal, (code, message, expected)) in (1..).zip(cases) {
        let pod = uuid::Uuid::new_v4();
        let tag = format!("{tag_prefix}:pod={pod}");
        let sent = app
            .ch
            .system_query("SELECT throwIf(1,?,toInt32(?))")
            .bind(message)
            .bind(code)
            .with_setting("allow_custom_error_code_in_throwif", "1")
            .with_setting("log_comment", &tag)
            .execute()
            .await;
        assert!(sent.is_err(), "the fixture query should fail: {code}");
        let mut stage = StageSnapshot::new("transform-staging", ordinal, since);
        stage.query_pod = Some(pod);
        stage.status = "failed";
        if expected == "pod_oom" {
            stage.reason = Some("pod_oom".into());
        }
        stages.push(stage);
    }
    app.ch.system_query("SYSTEM FLUSH LOGS").execute().await?;
    let end = Utc::now();
    for stage in &mut stages {
        stage.finished_at = Some(end);
    }
    let run = RunSnapshot {
        uid,
        name: "example".into(),
        connector: "example".into(),
        source: "source".into(),
        tenant: TEST_TENANT,
        created_at: since,
        execution: since,
        status: Some("failed"),
        finished_at: Some(end),
        stages,
    };
    store::save(&app.db, &app.cluster.namespace, &run, end).await?;
    reconcile(&app, end + chrono::Duration::seconds(9)).await?;
    let unsettled = saved_runs(&app).await?;
    assert!(
        unsettled[0].stages[0].reason.is_none(),
        "query log lookup ran before the flush settle wait"
    );

    reconcile(&app, end + chrono::Duration::seconds(10)).await?;
    let result = saved_runs(&app).await?;
    for (observed, (code, _, expected)) in result[0].stages.iter().zip(cases) {
        assert_eq!(
            observed.reason.as_deref(),
            Some(expected),
            "{code} on attempt {}",
            observed.attempt
        );
    }
    assert_eq!(result[0].stages.len(), cases.len());
    assert!(query(&app.ch, "", &tag_prefix, since, end).await?.is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_CLICKHOUSE_URL and INTEGRATION_TESTS_MARIADB_URL"]
async fn query_lookup_tolerates_clock_skew_at_both_stage_boundaries() -> Result<()> {
    let app = fixture_state().await?;
    let tag = uuid::Uuid::new_v4().to_string();
    let before = Utc::now();
    let sent = app
        .ch
        .system_query("SELECT throwIf(1,'User memory limit exceeded',toInt32(241))")
        .with_setting("allow_custom_error_code_in_throwif", "1")
        .with_setting("log_comment", &tag)
        .execute()
        .await;
    assert!(sent.is_err(), "the fixture query should fail");
    let after = Utc::now();
    app.ch.system_query("SYSTEM FLUSH LOGS").execute().await?;
    for (offset, expected) in [(-90, false), (-30, true), (30, true), (90, false)] {
        let skew = chrono::Duration::seconds(offset);
        let failure = query(&app.ch, "", &tag, before + skew, after + skew).await?;
        assert_eq!(failure.is_some(), expected, "clock offset: {offset}");
    }
    let failure = query(&app.ch, "", &tag, before, after).await?;
    assert_eq!(
        failure.map(|failure| failure.reason()).as_deref(),
        Some("clickhouse_user_memory_limit")
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_CLICKHOUSE_URL and INTEGRATION_TESTS_MARIADB_URL"]
async fn identity_failure_is_recovered_from_a_late_query_log_after_restart() -> Result<()> {
    let app = fixture_state().await?;
    let end = Utc::now() + chrono::Duration::seconds(60);
    let pod = uuid::Uuid::new_v4();
    let uid = save_failures(&app, end, &[("identity-seed", pod)]).await?;
    reconcile(&app, end + chrono::Duration::seconds(15)).await?;
    assert!(saved_runs(&app).await?[0].stages[0].reason.is_none());

    let tag = format!("insight:sync={uid}:stage=identity-seed:pod={pod}");
    let sent = app
        .ch
        .system_query("SELECT throwIf(1,'fixture',toInt32(47))")
        .with_setting("allow_custom_error_code_in_throwif", "1")
        .with_setting("log_comment", &tag)
        .execute()
        .await;
    assert!(sent.is_err(), "the fixture query should fail");
    app.ch.system_query("SYSTEM FLUSH LOGS").execute().await?;
    let mut restarted = fixture_state().await?;
    restarted.cluster.namespace = app.cluster.namespace.clone();
    drop(app);

    reconcile(&restarted, end + chrono::Duration::seconds(90)).await?;
    assert_eq!(
        saved_runs(&restarted).await?[0].stages[0].reason.as_deref(),
        Some("clickhouse_query_error:47:UNKNOWN_IDENTIFIER"),
        "a late query log should classify a persisted identity attempt after restart"
    );
    assert!(
        query(
            &restarted.ch,
            "",
            &tag,
            end + chrono::Duration::seconds(60),
            end + chrono::Duration::seconds(65)
        )
        .await?
        .is_none()
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_CLICKHOUSE_URL and INTEGRATION_TESTS_MARIADB_URL"]
async fn timed_out_query_lookup_does_not_block_other_stages_in_the_pass() -> Result<()> {
    let app = fixture_state().await?;
    let end = Utc::now();
    save_failures(
        &app,
        end,
        &[
            ("identity-seed", uuid::Uuid::new_v4()),
            ("transform-staging", uuid::Uuid::new_v4()),
            ("transform-legacy", uuid::Uuid::new_v4()),
        ],
    )
    .await?;
    let timeout = |entry: PendingFailure| async move {
        if entry.stage == "identity-seed" {
            tokio::time::timeout(Duration::ZERO, std::future::pending::<()>()).await?;
        }
        Ok(Some(QueryFailure {
            code: 241,
            name: "fixture".into(),
            server_memory: false,
            user_memory: false,
            peak_memory: 0,
        }))
    };
    reconcile_with(&app, end + chrono::Duration::minutes(11), timeout).await?;
    assert!(
        saved_runs(&app).await?[0]
            .stages
            .iter()
            .all(|stage| stage.reason.is_none()),
        "the final peak lookup must not change the expired failure reason"
    );

    let pass = reconcile_with(&app, end + chrono::Duration::seconds(15), timeout).await;
    let runs = saved_runs(&app).await?;
    assert_eq!(runs[0].stages.len(), 3);
    for stage in &runs[0].stages {
        let expected = (stage.stage != "identity-seed").then_some("clickhouse_memory_limit");
        assert_eq!(
            stage.reason.as_deref(),
            expected,
            "a timeout must not prevent updating {}",
            stage.stage
        );
    }
    pass
}

async fn save_failures(
    app: &AppState,
    end: DateTime<Utc>,
    stages: &[(&'static str, uuid::Uuid)],
) -> Result<String> {
    let since = end - chrono::Duration::minutes(2);
    let run = RunSnapshot {
        uid: uuid::Uuid::new_v4().to_string(),
        name: "example".into(),
        connector: "example".into(),
        source: "source".into(),
        tenant: TEST_TENANT,
        created_at: since,
        execution: since,
        status: Some("failed"),
        finished_at: Some(end),
        stages: stages
            .iter()
            .map(|&(name, pod)| {
                let mut stage = StageSnapshot::new(name, 1, since);
                stage.query_pod = Some(pod);
                stage.status = "failed";
                stage.finished_at = Some(end);
                stage
            })
            .collect(),
    };
    store::save(&app.db, &app.cluster.namespace, &run, end).await?;
    Ok(run.uid)
}

async fn saved_runs(app: &AppState) -> Result<Vec<history::Run>> {
    Ok(history::runs(
        &app.db,
        &app.cluster.namespace,
        "example",
        TEST_TENANT,
        Some("source"),
    )
    .await?)
}

async fn fixture_state() -> Result<AppState> {
    let url = std::env::var("INTEGRATION_TESTS_CLICKHOUSE_URL")?;
    let config = insight_clickhouse::Config::new(url, "default").with_auth(
        std::env::var("INTEGRATION_TESTS_CLICKHOUSE_USER")?,
        std::env::var("INTEGRATION_TESTS_CLICKHOUSE_PASSWORD")?,
    );
    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    crate::migration::Migrator::up(&db, None).await?;
    let mut cluster = crate::infra::cluster::Cluster::disabled();
    cluster.namespace = uuid::Uuid::new_v4().to_string();
    Ok(AppState {
        cluster,
        db,
        ch: insight_clickhouse::Client::new(config),
        identity: crate::infra::identity::IdentityClient::new("http://127.0.0.1:1")?,
        schedule_slots: tokio::sync::Semaphore::new(4),
        status_slots: tokio::sync::Semaphore::new(4),
        schedule_db_timeout: crate::domain::connector_schedules::DB_TIMEOUT,
        ingestion_read_slots: tokio::sync::Semaphore::new(4),
        audit: insight_audit::Emitter::disabled("connectors"),
    })
}

async fn log_query(ch: &insight_clickhouse::Client, tag: &str, count: u64) -> Result<u64> {
    ch.system_query(
        "SELECT length(groupArray(toString(number))) FROM numbers(?) SETTINGS max_threads=1",
    )
    .bind(count)
    .with_setting("log_comment", tag)
    .execute()
    .await?;
    ch.system_query("SYSTEM FLUSH LOGS").execute().await?;
    Ok(ch.system_query(
        "SELECT max(memory_usage) FROM system.query_log WHERE log_comment=? AND type='QueryFinish'"
    ).bind(tag).fetch_one().await?)
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_CLICKHOUSE_URL and INTEGRATION_TESTS_MARIADB_URL"]
async fn history_keeps_submitted_stage_settings_and_the_peak_of_its_finished_queries() -> Result<()>
{
    let app = fixture_state().await?;
    let start = Utc::now();
    let pod = uuid::Uuid::new_v4();
    let uid = uuid::Uuid::new_v4().to_string();
    let tag = format!("insight:sync={uid}:stage=transform-staging:pod={pod}");
    let early = log_query(&app.ch, &tag, 100).await?;

    let mut workflow: kube::api::DynamicObject = serde_json::from_value(serde_json::json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Workflow",
        "spec": {
            "workflowTemplateRef": {"name":"ingestion-pipeline"},
            "arguments": {"parameters":[
                {"name":"sync_resources","value":r#"{"dbt_cpu_millis":300,"dbt_query_memory_bytes":2}"#},
                {"name":"dbt_pod_patch","value":serde_json::json!({
                    "containers": [{
                        "name":"main",
                        "env":[{"name":"DBT_QUERY_MEMORY_BYTES","value":"5368709120"}],
                        "resources": {
                            "requests":{"cpu":"1200m","memory":"2147483648"},
                            "limits":{"cpu":"1200m","memory":"2147483648"}
                        }
                    }]
                }).to_string()}
            ]}
        }
    }))?;
    let end = Utc::now() + chrono::Duration::seconds(30);
    let mut stage = StageSnapshot::new("transform-staging", 1, start);
    stage.query_pod = Some(pod);
    stage.status = "failed";
    stage.finished_at = Some(end);
    stage.resources = Some(crate::domain::connector_schedules::resources::Resources {
        dbt_cpu_millis: Some(300),
        dbt_query_memory_bytes: Some(2),
        ..Default::default()
    });
    let mut run = RunSnapshot {
        uid,
        name: "example".into(),
        connector: "example".into(),
        source: "source".into(),
        tenant: TEST_TENANT,
        created_at: start,
        execution: start,
        status: Some("succeeded"),
        finished_at: Some(end),
        stages: vec![stage],
    };
    store::save(&app.db, &app.cluster.namespace, &run, end).await?;
    super::super::observe_resources(&workflow, &mut run.stages);
    store::save(&app.db, &app.cluster.namespace, &run, end).await?;
    let settings = serde_json::json!({
        "dbt_cpu_millis": 1200, "dbt_memory_bytes": 2_147_483_648_u64,
        "dbt_query_memory_bytes": 5_368_709_120_u64,
    });
    assert_eq!(
        serde_json::to_value(&saved_runs(&app).await?[0].stages[0].resources)?,
        settings
    );
    let parameters = workflow.data["spec"]["arguments"]["parameters"].take();
    super::super::observe_resources(&workflow, &mut run.stages);
    store::save(&app.db, &app.cluster.namespace, &run, end).await?;
    assert!(saved_runs(&app).await?[0].stages[0].resources.is_none());
    workflow.data["spec"]["arguments"]["parameters"] = parameters;
    super::super::observe_resources(&workflow, &mut run.stages);
    store::save(&app.db, &app.cluster.namespace, &run, end).await?;
    reconcile(&app, end + LOG_SETTLE_TIME).await?;
    assert_eq!(
        saved_runs(&app).await?[0].stages[0].peak_query_memory_bytes,
        None
    );

    let actual = log_query(&app.ch, &tag, 2_000_000).await?;
    assert!(actual > early, "late log must exceed the first sample");
    reconcile(
        &app,
        end + LOOKUP_WINDOW - chrono::Duration::milliseconds(1),
    )
    .await?;
    assert_eq!(
        saved_runs(&app).await?[0].stages[0].peak_query_memory_bytes,
        None
    );
    reconcile(&app, end + LOOKUP_WINDOW).await?;
    let saved = saved_runs(&app).await?;
    let attempt = &saved[0].stages[0];
    assert_eq!(serde_json::to_value(&attempt.resources)?, settings);
    assert_eq!(attempt.peak_query_memory_bytes, Some(actual));
    assert!(attempt.reason.is_none());
    Ok(())
}
