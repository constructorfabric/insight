use std::sync::Arc;

use axum::http::{Method, StatusCode};
use chrono::{TimeDelta, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use super::super::{instance_rows, instance_status};
use super::{
    ADMIN_ROLE, Harness, PERSON, PauseRow, R, Removals, TENANT_A, TENANT_B, pause, pause_of,
};
use crate::domain::connector_health::read_health;
use crate::domain::connector_instances::InstanceStatus;
use crate::domain::connector_schedules::{Instance, Tenant};
use crate::domain::connector_status::Decision;
use crate::test_support::audited_caller;

const CONFIGURED: (&str, &str) = ("connector.configured", "");
const CHECK_FAILED: (&str, &str) = ("connector.check_failed", "The token expired.");

#[derive(Debug, Clone, Copy)]
enum Job {
    Live,
    Suspended,
    WithoutSourceLabel,
}

#[derive(Debug)]
struct Seed {
    tenant: Uuid,
    connector: &'static str,
    source_id: &'static str,
    secret: bool,
    result: Option<(&'static str, &'static str)>,
    jobs: &'static [(&'static str, Job)],
    finished: &'static [(&'static str, &'static str)],
    run: bool,
}

impl Seed {
    const fn of(connector: &'static str, source_id: &'static str) -> Self {
        Self {
            tenant: TENANT_A,
            connector,
            source_id,
            secret: true,
            result: Some(CONFIGURED),
            jobs: &[],
            finished: &[],
            run: false,
        }
    }
}

fn seeds() -> [Seed; 18] {
    [
        Seed {
            result: None,
            ..Seed::of("github", "checking")
        },
        Seed {
            jobs: &[("github", Job::Live)],
            ..Seed::of("github", "working")
        },
        Seed {
            result: Some(CHECK_FAILED),
            jobs: &[("github", Job::Live)],
            ..Seed::of("github", "check-failed")
        },
        Seed {
            jobs: &[("github", Job::Live)],
            ..Seed::of("github", "paused-admin")
        },
        Seed {
            jobs: &[("github", Job::Suspended)],
            ..Seed::of("github", "paused-operator")
        },
        Seed {
            jobs: &[("github", Job::Live)],
            ..Seed::of("github", "paused-upgrade")
        },
        Seed {
            result: Some(CHECK_FAILED),
            jobs: &[("github", Job::Suspended)],
            ..Seed::of("github", "unapplied")
        },
        Seed::of("github", "no-job"),
        Seed {
            jobs: &[("github", Job::WithoutSourceLabel)],
            ..Seed::of("github", "unlabelled")
        },
        Seed {
            jobs: &[("zoom", Job::Live), ("zoom-joined", Job::Live)],
            finished: &[("zoom", "succeeded"), ("zoom-joined", "failed")],
            ..Seed::of("zoom", "main")
        },
        Seed {
            secret: false,
            result: None,
            jobs: &[("gitlab", Job::Live)],
            ..Seed::of("gitlab", "operated")
        },
        Seed {
            secret: false,
            result: None,
            jobs: &[("gitlab", Job::Live)],
            run: true,
            ..Seed::of("gitlab", "deleted")
        },
        Seed {
            result: Some(CHECK_FAILED),
            ..Seed::of("github-directory", "without-main")
        },
        Seed {
            result: Some(CHECK_FAILED),
            ..Seed::of("github-directory", "main-deleted")
        },
        Seed {
            secret: false,
            result: None,
            run: true,
            ..Seed::of("github", "main-deleted")
        },
        Seed {
            secret: false,
            result: None,
            jobs: &[("github-directory", Job::Live)],
            ..Seed::of("github-directory", "operated")
        },
        Seed {
            secret: false,
            result: None,
            run: true,
            ..Seed::of("github", "operated")
        },
        Seed {
            tenant: TENANT_B,
            result: Some(CHECK_FAILED),
            jobs: &[("github", Job::Suspended)],
            ..Seed::of("github", "working")
        },
    ]
}

async fn seeded() -> Result<Harness, Box<dyn std::error::Error>> {
    let pauses = vec![
        pause(Some("paused-admin"), true, false),
        pause(Some("paused-upgrade"), false, true),
        pause(None, false, false),
    ];
    seeded_with(pauses).await
}

async fn seeded_with(rows: Vec<PauseRow>) -> Result<Harness, Box<dyn std::error::Error>> {
    let harness = Harness::with_pauses(ADMIN_ROLE, rows).await?;
    let saved_at = Utc::now() - TimeDelta::minutes(5);
    for seed in seeds() {
        let tenant = seed.tenant.to_string();
        let revision = if seed.secret {
            put_secret(&harness, &seed, saved_at).await
        } else {
            let mut configured = harness.configured.lock().map_err(|_| "ledger")?;
            configured.push([seed.connector, &tenant, seed.source_id].map(str::to_owned));
            None
        };
        {
            let mut recorded = harness.recorded.lock().map_err(|_| "ledger")?;
            if let (Some((event, reason)), Some(revision)) = (seed.result, &revision) {
                let row = [
                    seed.connector,
                    &tenant,
                    seed.source_id,
                    revision,
                    event,
                    reason,
                ];
                recorded.results.push(row.map(str::to_owned));
                let bundled = harness.catalog.entry(seed.connector).into_iter();
                for part in bundled.flat_map(|entry| &entry.bundled_connectors) {
                    let (event, reason) = CONFIGURED;
                    let row = [&part.name, &tenant, seed.source_id, revision, event, reason];
                    recorded.results.push(row.map(str::to_owned));
                }
            }
            for (connector, status) in seed.finished {
                let row = [*connector, &tenant, seed.source_id, *status];
                recorded.finished.push(row.map(str::to_owned));
            }
        }
        for (connector, job) in seed.jobs {
            let job = cron_workflow(&seed, connector, *job)?;
            harness.stub.put_cron_workflow(job).await;
        }
        if seed.run {
            harness.stub.put_workflow(reconcile_run(&seed)?).await;
        }
    }
    Ok(harness)
}

async fn put_secret(
    harness: &Harness,
    seed: &Seed,
    saved_at: chrono::DateTime<Utc>,
) -> Option<String> {
    let name = format!("insight-c-{}-{}", seed.tenant, seed.source_id);
    harness
        .stub
        .put_secret(json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": {
                "name": name,
                "creationTimestamp": saved_at.to_rfc3339(),
                "labels": {
                    "app.kubernetes.io/part-of": "insight",
                    "insight.cyberfabric.com/tenant": seed.tenant.to_string(),
                    "insight.cyberfabric.com/managed-by": "connectors-api",
                },
                "annotations": {
                    "insight.cyberfabric.com/connector": seed.connector,
                    "insight.cyberfabric.com/source-id": seed.source_id,
                    "insight.cyberfabric.com/display-name": format!("Example {}", seed.source_id),
                    "insight.cyberfabric.com/updated-at": saved_at.to_rfc3339(),
                }
            },
            "data": {}
        }))
        .await;
    harness
        .stub
        .secrets()
        .await
        .iter()
        .find(|secret| secret["metadata"]["name"] == name)
        .and_then(|secret| secret["metadata"]["resourceVersion"].as_str())
        .map(str::to_owned)
}

fn cron_workflow(
    seed: &Seed,
    connector: &str,
    job: Job,
) -> Result<Value, Box<dyn std::error::Error>> {
    let tenant = Tenant::parse(seed.tenant).ok_or("tenant")?;
    let instance = Instance::parse(connector, seed.source_id)?;
    let mut object = json!({
        "apiVersion": "argoproj.io/v1alpha1", "kind": "CronWorkflow",
        "metadata": {
            "name": instance.workflow_name(tenant)?,
            "labels": {
                "app.kubernetes.io/component": "connector-sync",
                "insight.cyberfabric.com/tenant": seed.tenant.to_string(),
                "insight.cyberfabric.com/connector": connector,
                "insight.cyberfabric.com/source-id": seed.source_id,
            }
        },
        "spec": {"schedules": ["0 5 * * *"], "suspend": matches!(job, Job::Suspended)}
    });
    if let Job::WithoutSourceLabel = job {
        let labels = object["metadata"]["labels"]
            .as_object_mut()
            .ok_or("labels")?;
        labels.remove("insight.cyberfabric.com/source-id");
    }
    Ok(object)
}

fn reconcile_run(seed: &Seed) -> Result<Value, Box<dyn std::error::Error>> {
    let tenant = Tenant::parse(seed.tenant).ok_or("tenant")?;
    let instance = Instance::parse(seed.connector, seed.source_id)?;
    Ok(json!({
        "apiVersion": "argoproj.io/v1alpha1", "kind": "Workflow",
        "metadata": {
            "name": format!("reconcile-{}-example", instance.key(tenant)),
            "labels": {
                "app.kubernetes.io/component": "connector-reconcile",
                "insight.cyberfabric.com/tenant": seed.tenant.to_string(),
                "insight.cyberfabric.com/connector": seed.connector,
                "insight.cyberfabric.com/source-id": seed.source_id,
            }
        }
    }))
}

async fn single(harness: &Harness, instance: &Instance) -> Result<Option<Decision>, String> {
    let ctx = audited_caller(TENANT_A, PERSON, None).map_err(|error| error.to_string())?;
    let store = harness.store.as_deref();
    instance_status(&harness.state, &harness.catalog, store, &ctx, instance)
        .await
        .map_err(|error| format!("{error:?}"))
}

async fn listed(harness: &Harness, instance: &Instance) -> Result<Option<Decision>, String> {
    Ok(all_listed(harness)
        .await?
        .into_iter()
        .find(|row| instance.matches(&row.connector, &row.source_id))
        .map(|row| row.decision))
}

async fn all_listed(harness: &Harness) -> Result<Vec<InstanceStatus>, String> {
    let ctx = audited_caller(TENANT_A, PERSON, None).map_err(|error| error.to_string())?;
    let store = harness.store.as_deref();
    let scoped = harness
        .state
        .ch
        .scoped(&ctx)
        .map_err(|error| error.to_string())?;
    let health = read_health(scoped)
        .await
        .map_err(|error| error.to_string())?;
    instance_rows(
        &harness.state,
        &harness.catalog,
        store,
        &ctx,
        &health.summaries,
    )
    .await
    .map_err(|error| format!("{error:?}"))
}

fn shown(decision: Option<&Decision>) -> Value {
    decision.map_or(
        Value::Null,
        |decision| json!({"status": decision.status, "actions": decision.actions}),
    )
}

fn condition_of(decision: Option<Decision>) -> Value {
    decision.map_or(Value::Null, |decision| json!(decision.condition))
}

fn pause_reads(harness: &mut Harness) -> Result<String, &'static str> {
    let state = Arc::get_mut(&mut harness.state).ok_or("the state is shared")?;
    let log = std::mem::take(&mut state.db).into_transaction_log();
    Ok(format!("{log:?}"))
}

#[tokio::test]
async fn the_status_of_one_instance_is_the_status_the_list_gives_it() -> R {
    let harness = seeded().await?;

    for (connector, source_id, state, actions) in [
        ("github", "checking", json!("checking"), json!([])),
        (
            "github",
            "working",
            json!("working"),
            json!(["sync_now", "pause"]),
        ),
        ("github", "check-failed", json!("failing"), json!(["pause"])),
        ("github", "paused-admin", json!("paused"), json!(["resume"])),
        (
            "github",
            "paused-operator",
            json!("paused"),
            json!(["pause"]),
        ),
        (
            "github",
            "paused-upgrade",
            json!("paused"),
            json!(["pause"]),
        ),
        ("github", "unapplied", json!("failing"), json!(["pause"])),
        ("github", "no-job", json!("working"), json!([])),
        (
            "zoom",
            "main",
            json!("failing"),
            json!(["sync_now", "pause"]),
        ),
        (
            "zoom-joined",
            "main",
            json!("failing"),
            json!(["sync_now", "pause"]),
        ),
        (
            "gitlab",
            "operated",
            json!("working"),
            json!(["sync_now", "pause"]),
        ),
        (
            "github",
            "unlabelled",
            json!("working"),
            json!(["sync_now", "pause"]),
        ),
        ("gitlab", "deleted", Value::Null, Value::Null),
        ("github", "main-deleted", Value::Null, Value::Null),
        (
            "github-directory",
            "operated",
            json!("working"),
            json!(["sync_now", "pause"]),
        ),
        (
            "github-directory",
            "without-main",
            json!("failing"),
            json!([]),
        ),
        (
            "github-directory",
            "main-deleted",
            json!("failing"),
            json!([]),
        ),
    ] {
        let instance = Instance::parse(connector, source_id)?;

        let one = single(&harness, &instance).await?;
        let all = listed(&harness, &instance).await?;

        let case = format!("{connector}/{source_id}");
        let one = shown(one.as_ref());
        assert_eq!(one, shown(all.as_ref()), "{case}");
        assert_eq!(one["status"]["state"], state, "{case}: {one}");
        assert_eq!(one["actions"], actions, "{case}: {one}");
    }
    Ok(())
}

#[tokio::test]
async fn a_bundled_connector_with_a_secret_of_its_own_shows_once_as_part_of_its_main() -> R {
    let harness = Harness::with_pauses(ADMIN_ROLE, vec![pause(None, false, false)]).await?;
    let tenant = TENANT_A.to_string();
    let main = Seed::of("github", "github-example");
    put_secret(&harness, &main, Utc::now() - TimeDelta::hours(2)).await;
    let mut own = harness.stub.secrets().await.remove(0);
    own["metadata"]["name"] = json!("insight-github-directory-example");
    own["metadata"]["annotations"]["insight.cyberfabric.com/connector"] = json!("github-directory");
    harness.stub.put_secret(own).await;
    for secret in harness.stub.secrets().await {
        let connector = secret["metadata"]["annotations"]["insight.cyberfabric.com/connector"]
            .as_str()
            .ok_or("connector")?;
        let revision = secret["metadata"]["resourceVersion"]
            .as_str()
            .ok_or("revision")?;
        let (event, reason) = if connector == "github" {
            CONFIGURED
        } else {
            CHECK_FAILED
        };
        let row = [connector, &tenant, main.source_id, revision, event, reason];
        let mut recorded = harness.recorded.lock().map_err(|_| "ledger")?;
        recorded.results.push(row.map(str::to_owned));
        let mut configured = harness.configured.lock().map_err(|_| "ledger")?;
        configured.push([connector, &tenant, main.source_id].map(str::to_owned));
    }
    let bundled = Instance::parse("github-directory", main.source_id)?;

    let (_, _, list) = harness
        .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
        .await?;
    let statuses = all_listed(&harness).await?;
    let one = single(&harness, &bundled).await?;

    let rows = list["instances"].as_array().ok_or("instances")?;
    assert_eq!(rows.len(), 1, "{list}");
    assert_eq!(rows[0]["connector"], "github");
    assert_eq!(rows[0]["bundled"], json!(["github-directory"]));
    let of_bundled: Vec<&Decision> = statuses
        .iter()
        .filter(|row| bundled.matches(&row.connector, &row.source_id))
        .map(|row| &row.decision)
        .collect();
    assert_eq!(of_bundled.len(), 1, "{statuses:?}");
    let one = shown(one.as_ref());
    assert_eq!(one, shown(Some(of_bundled[0])));
    assert_eq!(one["status"]["state"], "working", "the check of the main");
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PartRunsOn {
    SecretOfMain,
    SecretOfMainMadeByOperator,
    OwnSecret,
    OwnSecretOfOperator,
    MainOfOperator,
}

#[derive(Debug)]
struct Given {
    runs_on: PartRunsOn,
    saved_minutes_ago: i64,
    main: Option<(&'static str, &'static str)>,
    part: Option<(&'static str, &'static str)>,
    job: Job,
    pause: Option<&'static str>,
    group_mark: bool,
}

const APPLIED: Given = Given {
    runs_on: PartRunsOn::SecretOfMain,
    saved_minutes_ago: 5,
    main: Some(CONFIGURED),
    part: Some(CONFIGURED),
    job: Job::Live,
    pause: None,
    group_mark: false,
};

const STOPPED: Given = Given {
    job: Job::Suspended,
    group_mark: true,
    ..APPLIED
};

const BUNDLE_SOURCE: &str = "github-example";

async fn bundle_harness(given: &Given) -> Result<Harness, Box<dyn std::error::Error>> {
    let mut pauses = vec![pause(None, false, false)];
    for connector in ["github", "github-directory"] {
        let mut row = pause_of(Some((connector, BUNDLE_SOURCE)), false, false);
        row.insert("bundle_unapplied", u64::from(given.group_mark).into());
        if let Some(column) = given.pause {
            row.insert(column, 1_u64.into());
        }
        pauses.push(row);
    }
    let harness = Harness::with_pauses(ADMIN_ROLE, pauses).await?;
    let main = Seed::of("github", BUNDLE_SOURCE);
    let saved_at = Utc::now() - TimeDelta::minutes(given.saved_minutes_ago);
    let mut revision = match given.runs_on {
        PartRunsOn::MainOfOperator => None,
        _ => put_secret(&harness, &main, saved_at).await,
    };
    if given.runs_on == PartRunsOn::SecretOfMainMadeByOperator {
        let mut secret = harness.stub.secrets().await.remove(0);
        let labels = secret["metadata"]["labels"]
            .as_object_mut()
            .ok_or("labels")?;
        labels.remove("insight.cyberfabric.com/managed-by");
        harness.stub.put_secret(secret).await;
        let saved = harness.stub.secrets().await.remove(0);
        revision = saved["metadata"]["resourceVersion"]
            .as_str()
            .map(str::to_owned);
    }
    if given.runs_on == PartRunsOn::OwnSecret {
        let mut own = harness.stub.secrets().await.remove(0);
        own["metadata"]["name"] = json!("insight-github-directory-example");
        own["metadata"]["annotations"]["insight.cyberfabric.com/connector"] =
            json!("github-directory");
        harness.stub.put_secret(own).await;
    }
    let tenant = TENANT_A.to_string();
    for (connector, result) in [("github", given.main), ("github-directory", given.part)] {
        let mut job = cron_workflow(&main, connector, given.job)?;
        if given.runs_on == PartRunsOn::OwnSecretOfOperator {
            job["metadata"]["labels"]["insight.cyberfabric.com/secret-revision"] = json!("1");
        }
        harness.stub.put_cron_workflow(job).await;
        let key = [connector, &tenant, BUNDLE_SOURCE].map(str::to_owned);
        harness.configured.lock().map_err(|_| "ledger")?.push(key);
        if let (Some((event, reason)), Some(revision)) = (result, &revision) {
            let row = [connector, &tenant, BUNDLE_SOURCE, revision, event, reason];
            let mut recorded = harness.recorded.lock().map_err(|_| "ledger")?;
            recorded.results.push(row.map(str::to_owned));
        }
    }
    Ok(harness)
}

fn row(status: &Value, actions: &[&str]) -> Value {
    json!({"status": status, "actions": actions})
}

fn checks_of_a_bundle() -> [(Given, Value); 5] {
    let working = || row(&json!({"state": "working"}), &["sync_now", "pause"]);
    let checking = || row(&json!({"state": "checking"}), &["pause"]);
    let reason = "GitHub Directory: The token expired.";
    let failing = row(&json!({"state": "failing", "reason": reason}), &["pause"]);
    let failed = Some(CHECK_FAILED);
    let operator = PartRunsOn::OwnSecretOfOperator;
    [
        (APPLIED, working()),
        (
            Given {
                part: failed,
                ..APPLIED
            },
            failing,
        ),
        (
            Given {
                part: None,
                ..APPLIED
            },
            checking(),
        ),
        (
            Given {
                part: None,
                saved_minutes_ago: 61,
                ..APPLIED
            },
            working(),
        ),
        (
            Given {
                part: failed,
                runs_on: operator,
                ..APPLIED
            },
            working(),
        ),
    ]
}

fn stops_of_a_bundle() -> [(Given, Value); 11] {
    let checking = || row(&json!({"state": "checking"}), &["pause"]);
    let paused =
        |cause: &str, action: &str| row(&json!({"state": "paused", "cause": cause}), &[action]);
    let reason = "GitHub Directory: The token expired.";
    let failing = row(&json!({"state": "failing", "reason": reason}), &["pause"]);
    let no_answer =
        "The connection check did not run. Insight keeps trying. If this lasts, ask your operator.";
    let not_run = || {
        row(
            &json!({"state": "failing", "reason": no_answer}),
            &["pause"],
        )
    };
    let old = || Given {
        saved_minutes_ago: 61,
        ..STOPPED
    };
    [
        (STOPPED, checking()),
        (old(), not_run()),
        (
            Given {
                part: None,
                ..old()
            },
            not_run(),
        ),
        (
            Given {
                main: None,
                ..old()
            },
            not_run(),
        ),
        (
            Given {
                runs_on: PartRunsOn::SecretOfMainMadeByOperator,
                ..STOPPED
            },
            checking(),
        ),
        (
            Given {
                part: Some(CHECK_FAILED),
                ..STOPPED
            },
            failing,
        ),
        (
            Given {
                pause: Some("manual"),
                ..STOPPED
            },
            paused("admin", "resume"),
        ),
        (
            Given {
                pause: Some("legacy"),
                ..STOPPED
            },
            paused("operator", "pause"),
        ),
        (
            Given {
                pause: Some("technical"),
                ..STOPPED
            },
            paused("upgrade", "pause"),
        ),
        (
            Given {
                group_mark: false,
                ..STOPPED
            },
            paused("operator", "pause"),
        ),
        (
            Given {
                runs_on: PartRunsOn::MainOfOperator,
                ..STOPPED
            },
            paused("operator", "pause"),
        ),
    ]
}

#[tokio::test]
async fn every_surface_gives_a_main_and_the_parts_on_its_secret_one_status() -> R {
    for (given, expected) in checks_of_a_bundle().into_iter().chain(stops_of_a_bundle()) {
        let harness = bundle_harness(&given).await?;

        let (_, _, list) = harness
            .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
            .await?;
        let url = format!("/v1/connectors/github/{BUNDLE_SOURCE}");
        let (_, _, read) = harness.call(TENANT_A, Method::GET, &url, &[], None).await?;
        for (surface, row) in [("list", &list["instances"][0]), ("single read", &read)] {
            let row = json!({"status": row["status"], "actions": row["actions"]});
            assert_eq!(row, expected, "{surface}: {given:?}");
        }
        for connector in ["github", "github-directory"] {
            let instance = Instance::parse(connector, BUNDLE_SOURCE)?;
            let gate = single(&harness, &instance).await?;
            let health = listed(&harness, &instance).await?;
            let case = format!("{connector}: {given:?}");
            assert_eq!(
                shown(gate.as_ref()),
                expected,
                "schedule and sync now of {case}"
            );
            assert_eq!(shown(health.as_ref()), expected, "health page of {case}");
            for condition in [
                &read["condition"],
                &condition_of(gate),
                &condition_of(health),
            ] {
                assert_eq!(*condition, list["instances"][0]["condition"], "{case}");
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn no_surface_waits_for_a_bundled_connector_with_a_stored_secret_of_its_own() -> R {
    for part in [None, Some(CHECK_FAILED)] {
        let given = Given {
            part,
            runs_on: PartRunsOn::OwnSecret,
            ..APPLIED
        };
        let harness = bundle_harness(&given).await?;

        let (_, _, list) = harness
            .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
            .await?;

        let url = format!("/v1/connectors/github/{BUNDLE_SOURCE}");
        let (_, _, read) = harness.call(TENANT_A, Method::GET, &url, &[], None).await?;
        let working = row(&json!({"state": "working"}), &["sync_now", "pause"]);
        for (surface, shown) in [("list", &list["instances"][0]), ("single read", &read)] {
            let shown = json!({"status": shown["status"], "actions": shown["actions"]});
            assert_eq!(shown, working, "{surface}: {given:?}");
        }
        for connector in ["github", "github-directory"] {
            let instance = Instance::parse(connector, BUNDLE_SOURCE)?;
            let gate = single(&harness, &instance).await?;
            let health = listed(&harness, &instance).await?;
            let case = format!("{connector}: {given:?}");
            assert_eq!(shown(gate.as_ref()), working, "sync now of {case}");
            assert_eq!(shown(health.as_ref()), working, "health page of {case}");
            let confirmed = json!({"connection": {"state": "confirmed"}, "pause": null});
            for condition in [
                &list["instances"][0]["condition"],
                &read["condition"],
                &condition_of(gate),
                &condition_of(health),
            ] {
                assert_eq!(*condition, confirmed, "{case}");
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_failure_that_lands_during_a_read_never_shows_the_main_as_working() -> R {
    let labelled_by_the_first_save = Given {
        part: None,
        runs_on: PartRunsOn::OwnSecretOfOperator,
        ..APPLIED
    };
    let instance = Instance::parse("github", BUNDLE_SOURCE)?;
    let tenant = TENANT_A.to_string();
    let result = |connector: &str, (event, reason): (&str, &str)| {
        [connector, &tenant, BUNDLE_SOURCE, "2", event, reason].map(str::to_owned)
    };
    for surface in ["schedule and sync now", "health page"] {
        let harness = bundle_harness(&labelled_by_the_first_save).await?;
        let second_save = harness.stub.secrets().await.remove(0);
        harness.stub.put_secret(second_save).await;
        {
            let mut recorded = harness.recorded.lock().map_err(|_| "ledger")?;
            recorded.results.push(result("github", CONFIGURED));
            recorded.result_after_the_labels = Some(result("github-directory", CHECK_FAILED));
        }

        let decision = if surface == "health page" {
            listed(&harness, &instance).await?
        } else {
            single(&harness, &instance).await?
        };

        let status = &shown(decision.as_ref())["status"];
        assert_eq!(*status, json!({"state": "checking"}), "{surface}");
        let checking = json!({"connection": {"state": "checking"}, "pause": null});
        assert_eq!(condition_of(decision), checking, "{surface}");
    }
    Ok(())
}

#[tokio::test]
async fn the_status_of_one_instance_reads_only_that_instance_and_its_bundled_connectors() -> R {
    let mut harness = seeded().await?;
    let instance = Instance::parse("zoom-joined", "main")?;
    let seen_lists = harness.stub.list_calls().await.len();
    let seen_queries = harness.recorded.lock().map_err(|_| "ledger")?.queries.len();

    let decision = single(&harness, &instance).await?;

    assert!(decision.is_some());
    let calls = harness.stub.list_calls().await.split_off(seen_lists);
    let asked: Vec<(&str, &str, Option<&str>)> = calls
        .iter()
        .map(|call| {
            (
                call.resource,
                call.selector.as_str(),
                call.fields.as_deref(),
            )
        })
        .collect();
    let secrets =
        format!("app.kubernetes.io/part-of=insight,insight.cyberfabric.com/tenant={TENANT_A}");
    let name = format!("metadata.name=insight-c-{TENANT_A}-main");
    let runs = format!(
        "app.kubernetes.io/component=connector-reconcile,insight.cyberfabric.com/tenant={TENANT_A},\
         insight.cyberfabric.com/connector=zoom,insight.cyberfabric.com/source-id=main"
    );
    let jobs = format!(
        "app.kubernetes.io/component=connector-sync,insight.cyberfabric.com/tenant={TENANT_A},\
         insight.cyberfabric.com/connector in (zoom,zoom-joined)"
    );
    let expected = [
        ("secrets", secrets.as_str(), Some(name.as_str())),
        ("workflows", runs.as_str(), None),
        ("cronworkflows", jobs.as_str(), None),
    ];
    for call in &expected {
        assert!(asked.contains(call), "{call:?} not in {asked:?}");
    }
    assert_eq!(asked.len(), expected.len(), "{asked:?}");

    let queries = harness
        .recorded
        .lock()
        .map_err(|_| "ledger")?
        .queries
        .split_off(seen_queries);
    for marker in ["schedule_suspended", "finished_status"] {
        let query = queries
            .iter()
            .find(|query| query.contains(marker))
            .ok_or(marker)?;
        assert!(
            query.contains("[('zoom','main'),('zoom-joined','main')]"),
            "{query}"
        );
    }
    let others = [
        "'checking'",
        "'working'",
        "'no-job'",
        "'operated'",
        "'github'",
    ];
    for query in &queries {
        assert!(!others.iter().any(|other| query.contains(other)), "{query}");
    }

    let pauses = pause_reads(&mut harness)?;
    assert!(pauses.contains("\"zoom-joined\""), "{pauses}");
    assert!(!pauses.contains("\"working\""), "{pauses}");
    Ok(())
}

#[tokio::test]
async fn the_status_of_one_instance_never_reads_the_same_instance_of_another_tenant() -> R {
    let harness = seeded().await?;
    let instance = Instance::parse("github", "working")?;
    let foreign_secret = format!("insight-c-{TENANT_B}-working");
    let foreign_job = instance.workflow_name(Tenant::parse(TENANT_B).ok_or("tenant")?)?;
    let seen = harness.stub.list_calls().await.len();

    let decision = single(&harness, &instance).await?;

    let one = shown(decision.as_ref());
    assert_eq!(one["status"], json!({"state": "working"}), "{one}");
    let calls = harness.stub.list_calls().await.split_off(seen);
    let served: Vec<&str> = calls
        .iter()
        .flat_map(|call| &call.served)
        .map(String::as_str)
        .collect();
    assert!(!served.contains(&foreign_secret.as_str()), "{served:?}");
    assert!(!served.contains(&foreign_job.as_str()), "{served:?}");
    let tenant = TENANT_A.to_string();
    assert!(
        calls.iter().all(|call| call.selector.contains(&tenant)),
        "{calls:?}"
    );
    Ok(())
}

#[tokio::test]
async fn the_status_of_one_instance_waits_for_a_status_slot_and_gives_it_back() -> R {
    let harness = seeded().await?;
    let instance = Instance::parse("github", "working")?;
    let busy = harness.state.status_slots.acquire_many(4).await?;
    tokio::time::pause();

    let unread = single(&harness, &instance).await;

    assert!(unread.is_err(), "{unread:?}");
    drop(busy);
    tokio::time::resume();
    let read = single(&harness, &instance).await?;
    assert!(read.is_some());
    assert_eq!(harness.state.status_slots.available_permits(), 4);
    Ok(())
}

#[tokio::test]
async fn the_health_page_reads_the_health_of_the_ledger_once() -> R {
    let harness = seeded().await?;

    let (status, _, health) = harness
        .call(TENANT_A, Method::GET, "/v1/connector-health", &[], None)
        .await?;

    assert_eq!(status, StatusCode::OK, "{health}");
    let reads = harness
        .recorded
        .lock()
        .map_err(|_| "ledger")?
        .queries
        .iter()
        .filter(|query| query.contains("AS interval_ms"))
        .count();
    assert_eq!(reads, 1);
    let shown = health["connectors"]
        .as_array()
        .ok_or("connectors")?
        .iter()
        .find(|row| row["connector"] == "gitlab" && row["source_id"] == "operated")
        .map(|row| row["status"].clone());
    assert_eq!(shown, Some(json!({"state": "working"})), "{health}");
    Ok(())
}

#[tokio::test]
async fn a_health_row_names_its_instance_as_the_instance_list_does() -> R {
    let harness = seeded_with(vec![finished_run("gitlab", "gone")]).await?;
    let operated = ["zoom", &TENANT_A.to_string(), "operated"].map(str::to_owned);
    harness
        .configured
        .lock()
        .map_err(|_| "ledger")?
        .push(operated);

    let (status, _, list) = harness
        .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
        .await?;
    assert_eq!(status, StatusCode::OK, "{list}");
    let (status, _, health) = harness
        .call(TENANT_A, Method::GET, "/v1/connector-health", &[], None)
        .await?;
    assert_eq!(status, StatusCode::OK, "{health}");
    let instances = list["instances"].as_array().ok_or("instances")?;
    let rows = health["connectors"].as_array().ok_or("connectors")?;

    let find = |rows: &[Value], connector: &str, source_id: &str| {
        rows.iter()
            .find(|row| row["connector"] == connector && row["source_id"] == source_id)
            .cloned()
    };
    for (connector, source_id, title, included_with) in [
        ("zoom", "main", "Zoom", None),
        ("zoom-joined", "main", "Zoom Joined Meetings", Some("zoom")),
        ("zoom", "operated", "Zoom", None),
        (
            "zoom-joined",
            "operated",
            "Zoom Joined Meetings",
            Some("zoom"),
        ),
        ("gitlab", "gone", "GitLab", None),
    ] {
        let case = format!("{connector}/{source_id}");
        let instance = find(instances, included_with.unwrap_or(connector), source_id);
        let row = find(rows, connector, source_id).ok_or("row")?;

        assert_eq!(instance.is_none(), source_id == "gone", "{case}");
        let instance = instance.unwrap_or_default();
        for fact in ["display_name", "read_only"] {
            assert_eq!(row[fact], instance[fact], "{case} {fact}");
        }
        assert_eq!(row["included_with"], json!(included_with), "{case}");
        assert_eq!(row["title"], title, "{case}");
        let bundled = instance["bundled"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            bundled.contains(&json!(connector)),
            included_with.is_some(),
            "{case}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn an_unreadable_instance_list_fails_both_answers_with_the_same_status() -> R {
    for (refused, expected) in [
        (false, StatusCode::SERVICE_UNAVAILABLE),
        (true, StatusCode::INTERNAL_SERVER_ERROR),
    ] {
        let harness = seeded().await?;
        if refused {
            harness.stub.refuse_list("secrets").await;
        } else {
            let delay = std::time::Duration::ZERO;
            harness.stub.serve_endless_empty_pages(delay).await;
        }

        for path in ["/v1/connectors", "/v1/connector-health"] {
            let (status, _, body) = harness.call(TENANT_A, Method::GET, path, &[], None).await?;

            assert_eq!(status, expected, "{path} refused {refused}: {body}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_ledger_that_cannot_be_read_fails_the_whole_health_answer() -> R {
    let harness = seeded_with(vec![finished_run("github", "gone")]).await?;
    harness.ledger.abort();

    let (status, _, health) = harness
        .call(TENANT_A, Method::GET, "/v1/connector-health", &[], None)
        .await?;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{health}");
    assert!(health.get("connectors").is_none(), "{health}");
    Ok(())
}

#[tokio::test]
async fn a_failed_history_read_without_stored_runs_answers_503() -> R {
    let harness = Harness::start(ADMIN_ROLE).await?;
    harness.ledger.abort();
    let path = "/v1/connector-health/github/syncs";

    let (status, _, history) = harness.call(TENANT_A, Method::GET, path, &[], None).await?;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{history}");
    Ok(())
}

async fn both_answers(
    harness: &Harness,
) -> Result<(Vec<String>, Vec<String>), Box<dyn std::error::Error>> {
    let mut answers = Vec::new();
    for (path, field) in [
        ("/v1/connectors", "instances"),
        ("/v1/connector-health", "connectors"),
    ] {
        let (status, _, body) = harness.call(TENANT_A, Method::GET, path, &[], None).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        let rows = body[field].as_array().ok_or("rows")?;
        let names = rows
            .iter()
            .filter_map(|row| {
                Some(format!(
                    "{}/{}",
                    row["connector"].as_str()?,
                    row["source_id"].as_str()?
                ))
            })
            .collect();
        answers.push(names);
    }
    let health = answers.pop().ok_or("health")?;
    let list = answers.pop().ok_or("list")?;
    Ok((list, health))
}

#[tokio::test]
async fn a_removal_record_hides_a_connector_that_has_no_settings() -> R {
    let harness = seeded().await?;
    let tenant = TENANT_A.to_string();
    let removed = [
        ["gitlab", &tenant, "operated"],
        ["github", &tenant, "working"],
    ]
    .map(|instance| instance.map(str::to_owned));
    let (operated, stored) = ("gitlab/operated".to_owned(), "github/working".to_owned());

    let (list, health) = both_answers(&harness).await?;
    assert!(
        list.contains(&operated) && health.contains(&operated),
        "without a record"
    );

    harness.recorded.lock().map_err(|_| "ledger")?.removals = Removals::Rows(removed.to_vec());
    let (list, health) = both_answers(&harness).await?;

    assert!(!list.contains(&operated), "{list:?}");
    assert!(!health.contains(&operated), "{health:?}");
    assert!(list.contains(&stored), "it has settings: {list:?}");
    assert!(health.contains(&stored), "it has settings: {health:?}");
    Ok(())
}

// WORKAROUND: the mock database gives the same rows to each read, so this row is a pause and a run.
fn finished_run(connector: &'static str, source_id: &'static str) -> PauseRow {
    let at = Utc::now() - TimeDelta::hours(1);
    let mut row = pause_of(Some((connector, source_id)), false, false);
    row.extend([
        ("sync_id", "example".into()),
        ("workflow_name", "example".into()),
        ("insight_tenant_id", TENANT_A.into()),
        ("run_status", "succeeded".into()),
        ("run_start", at.into()),
        ("execution_started_at", at.into()),
        ("run_end", at.into()),
        ("workflow_end", at.into()),
        ("stage", "".into()),
        ("attempt", 0_u32.into()),
        ("status", "".into()),
        ("queued_at", at.into()),
    ]);
    for column in ["waits", "airbyte_job_id", "reason", "resources"] {
        row.insert(column, None::<String>.into());
    }
    for column in ["started_at", "finished_at"] {
        row.insert(column, None::<chrono::DateTime<Utc>>.into());
    }
    for column in ["records_reported", "peak_query_memory_bytes"] {
        row.insert(column, None::<u64>.into());
    }
    row
}

#[tokio::test]
async fn a_removal_record_hides_a_connector_that_only_an_old_run_names() -> R {
    let harness = seeded_with(vec![finished_run("github", "gone")]).await?;
    let gone = "github/gone".to_owned();

    let (_, health) = both_answers(&harness).await?;
    assert!(health.contains(&gone), "without a record: {health:?}");

    let removed = ["github", &TENANT_A.to_string(), "gone"].map(str::to_owned);
    harness.recorded.lock().map_err(|_| "ledger")?.removals = Removals::Rows(vec![removed]);
    let (_, health) = both_answers(&harness).await?;

    assert!(!health.contains(&gone), "{health:?}");
    Ok(())
}

#[tokio::test]
async fn the_health_answer_puts_a_failed_connection_first_and_a_removed_connector_last() -> R {
    let harness = seeded().await?;

    let (_, health) = both_answers(&harness).await?;

    assert_eq!(
        health.first_chunk(),
        Some(&["github/check-failed", "github-directory/check-failed"].map(str::to_owned)),
        "{health:?}"
    );
    assert_eq!(
        health.last().map(String::as_str),
        Some("gitlab/deleted"),
        "{health:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_connector_that_no_tick_names_shows_its_schedule_request() -> R {
    let harness = seeded_with(Vec::new()).await?;

    let (status, _, health) = harness
        .call(TENANT_A, Method::GET, "/v1/connector-health", &[], None)
        .await?;

    assert_eq!(status, StatusCode::OK, "{health}");
    let row = health["connectors"]
        .as_array()
        .ok_or("connectors")?
        .iter()
        .find(|row| row["connector"] == "github" && row["source_id"] == "working")
        .ok_or("row")?;
    assert_eq!(row["schedule_request"]["revision"], 0, "{row}");
    Ok(())
}

#[tokio::test]
async fn a_failed_read_of_the_removals_leaves_every_connector_in_the_answers() -> R {
    let harness = seeded().await?;
    harness.recorded.lock().map_err(|_| "ledger")?.removals = Removals::Refused;

    let (list, health) = both_answers(&harness).await?;

    let operated = "gitlab/operated".to_owned();
    assert!(list.contains(&operated), "{list:?}");
    assert!(health.contains(&operated), "{health:?}");
    Ok(())
}

#[tokio::test]
async fn the_status_of_one_instance_answers_while_every_write_slot_is_taken() -> R {
    let harness = seeded().await?;
    let instance = Instance::parse("github", "working")?;
    let _writes = harness.state.schedule_slots.acquire_many(4).await?;

    let read = single(&harness, &instance).await?;

    assert!(read.is_some());
    Ok(())
}

#[tokio::test]
async fn a_write_takes_its_slot_while_every_status_slot_is_taken() -> R {
    let harness = Harness::start(ADMIN_ROLE).await?;
    let _reads = harness.state.status_slots.acquire_many(4).await?;

    let (status, _, created) = harness.create(TENANT_A, super::github()).await?;

    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(harness.stub.workflows().await.len(), 1);
    Ok(())
}
