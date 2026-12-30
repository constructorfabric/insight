use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};
use kube::api::DynamicObject;
use serde_json::json;
use uuid::Uuid;

use super::{Facts, InstanceStatus, rows, statuses, sync_parts};
use crate::domain::connector_catalog::{ConnectorCatalog, load};
use crate::domain::connector_health::{
    ConnectorSummary, InstanceKey, RunOutcome, RunResult, SyncStatus,
};
use crate::domain::connector_instances::dto::ConnectorInstance;
use crate::domain::connector_instances::store::Stored;
use crate::domain::connector_instances::{Fields, ManagedBy, Revision, StoredData};
use crate::domain::connector_schedules::{Instance, Pauses, Tenant};
use crate::domain::connector_status::{
    Action, Condition, Connection, Decision, PauseCause, Status,
};

type R = Result<(), Box<dyn std::error::Error>>;

const TOKEN: &str = "example-github-token";
const REVISION: &str = "7";
const OLDER_REVISION: &str = "6";
const REVISION_LABEL: &str = "insight.cyberfabric.com/secret-revision";
const MANAGED_BY_LABEL: &str = "insight.cyberfabric.com/managed-by";
const REFUSED: &str = "GitHub refused the token: 401 Bad credentials.";

fn tenant(id: u128) -> Result<Tenant, &'static str> {
    Tenant::parse(Uuid::from_u128(id)).ok_or("tenant")
}

fn saved_at() -> Result<DateTime<Utc>, chrono::ParseError> {
    "2026-12-16T10:00:00Z".parse()
}

fn github(
    catalog: &ConnectorCatalog,
    source_id: &str,
    token: &str,
) -> Result<Stored, Box<dyn std::error::Error>> {
    let entry = catalog.entry("github").ok_or("github")?;
    let form = json!({
        "github_token": token,
        "github_organizations": ["example-org"],
        "github_start_date": "2026-01-15",
    });
    let data = Fields::validate(entry, form.as_object().ok_or("form")?)
        .map_err(|v| format!("{v:?}"))?
        .encode();
    Ok(Stored {
        name: format!("insight-c-example-{source_id}"),
        instance: Instance::parse("github", source_id)?,
        display_name: "Example".to_owned(),
        managed_by: ManagedBy::ConnectorsApi,
        data: StoredData::new(data.entries().clone()),
        revision: Revision::new(REVISION.to_owned()),
        created_by: None,
        created_at: Some(saved_at()?),
        updated_by: None,
        updated_at: None,
    })
}

fn key(tenant: Tenant, connector: &str, source_id: &str) -> InstanceKey {
    InstanceKey {
        connector: connector.to_owned(),
        tenant_id: tenant.to_string(),
        source_id: source_id.to_owned(),
    }
}

fn summary(tenant: Tenant, connector: &str, source_id: &str, configured: bool) -> ConnectorSummary {
    ConnectorSummary {
        instance: key(tenant, connector, source_id),
        configured,
        schedule: None,
        last_sync: None,
    }
}

#[derive(Default)]
struct Given {
    health: Vec<ConnectorSummary>,
    finished: HashMap<InstanceKey, SyncStatus>,
    results: Vec<RunResult>,
    runs: Vec<Instance>,
    pauses: Pauses,
    cron_workflows: Vec<DynamicObject>,
}

fn facts(given: &Given) -> Result<Facts<'_>, chrono::ParseError> {
    Ok(Facts {
        health: &given.health,
        finished: &given.finished,
        results: &given.results,
        pauses: &given.pauses,
        runs: &given.runs,
        cron_workflows: &given.cron_workflows,
        now: saved_at()? + Duration::minutes(10),
    })
}

fn listed(
    catalog: &ConnectorCatalog,
    tenant: Tenant,
    stored: Vec<Stored>,
    given: &Given,
) -> Result<Vec<ConnectorInstance>, chrono::ParseError> {
    Ok(rows(catalog, tenant, stored, &facts(given)?))
}

fn decision_of(statuses: &[InstanceStatus], connector: &str) -> Option<Decision> {
    statuses
        .iter()
        .find(|status| status.connector == connector)
        .map(|status| status.decision.clone())
}

fn failing(reason: &str) -> serde_json::Value {
    json!({"state": "failing", "reason": reason})
}

fn status_of(rows: &[ConnectorInstance], connector: &str, source_id: &str) -> serde_json::Value {
    find(rows, connector, source_id)
        .and_then(|row| serde_json::to_value(&row.status).ok())
        .unwrap_or_default()
}

fn result(tenant: Tenant, source_id: &str, revision: &str, outcome: RunOutcome) -> RunResult {
    RunResult {
        instance: key(tenant, "github", source_id),
        revision: revision.to_owned(),
        outcome,
    }
}

fn bundled_passed(tenant: Tenant, source_id: &str) -> RunResult {
    RunResult {
        instance: key(tenant, "github-directory", source_id),
        ..result(tenant, source_id, REVISION, RunOutcome::Configured)
    }
}

fn refused() -> RunOutcome {
    RunOutcome::CheckFailed {
        reason: REFUSED.to_owned(),
    }
}

fn sync_cron_workflow(
    tenant: Tenant,
    source_id: &str,
    labels: &[(&str, &str)],
) -> Result<DynamicObject, Box<dyn std::error::Error>> {
    cron_workflow(tenant, "github", source_id, labels, false)
}

fn cron_workflow(
    tenant: Tenant,
    connector: &str,
    source_id: &str,
    labels: &[(&str, &str)],
    suspended: bool,
) -> Result<DynamicObject, Box<dyn std::error::Error>> {
    let mut all = json!({
        "insight.cyberfabric.com/tenant": tenant.to_string(),
        "insight.cyberfabric.com/connector": connector,
        "insight.cyberfabric.com/source-id": source_id,
    });
    for (key, value) in labels {
        all[*key] = json!(value);
    }
    Ok(serde_json::from_value(json!({
        "metadata": {
            "name": Instance::parse(connector, source_id)?.workflow_name(tenant)?,
            "labels": all,
        },
        "spec": {"suspend": suspended},
    }))?)
}

fn find<'a>(
    rows: &'a [ConnectorInstance],
    connector: &str,
    source_id: &str,
) -> Option<&'a ConnectorInstance> {
    rows.iter()
        .find(|row| row.connector == connector && row.source_id == source_id)
}

#[test]
fn a_saved_instance_shows_only_the_result_of_its_current_revision() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;
    let given = Given {
        results: vec![
            result(owner, "stale-pass", OLDER_REVISION, RunOutcome::Configured),
            result(owner, "stale-failure", OLDER_REVISION, refused()),
            result(owner, "working", REVISION, RunOutcome::Configured),
            bundled_passed(owner, "working"),
            result(owner, "failing", REVISION, refused()),
        ],
        ..Given::default()
    };
    let cases = [
        ("checking", json!({"state": "checking"})),
        ("stale-pass", json!({"state": "checking"})),
        ("stale-failure", json!({"state": "checking"})),
        ("working", json!({"state": "working"})),
        ("failing", failing(REFUSED)),
    ];
    let stored = cases
        .iter()
        .map(|(source_id, _)| github(&catalog, source_id, TOKEN))
        .collect::<Result<Vec<_>, _>>()?;

    let rows = listed(&catalog, owner, stored, &given)?;

    for (source_id, expected) in cases {
        assert_eq!(
            status_of(&rows, "github", source_id),
            expected,
            "{source_id}"
        );
    }
    Ok(())
}

#[test]
fn a_result_of_another_tenant_never_sets_the_status() -> R {
    let catalog = load(false)?;
    let (owner, other) = (tenant(1)?, tenant(2)?);
    let given = Given {
        results: vec![result(other, "shared", REVISION, refused())],
        ..Given::default()
    };

    let rows = listed(
        &catalog,
        owner,
        vec![github(&catalog, "shared", TOKEN)?],
        &given,
    )?;

    assert_eq!(
        status_of(&rows, "github", "shared"),
        json!({"state": "checking"})
    );
    Ok(())
}

#[test]
fn the_check_runs_for_one_hour_from_the_last_save_of_the_settings() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;
    let mut changed = github(&catalog, "changed", TOKEN)?;
    changed.created_at = Some(saved_at()? - Duration::days(30));
    changed.updated_at = Some(saved_at()?);
    let mut old = github(&catalog, "old", TOKEN)?;
    old.created_at = Some(saved_at()? - Duration::days(30));

    let rows = listed(&catalog, owner, vec![changed, old], &Given::default())?;

    assert_eq!(
        status_of(&rows, "github", "changed"),
        json!({"state": "checking"})
    );
    assert_eq!(
        status_of(&rows, "github", "old"),
        failing(
            "The connection check did not run. Insight keeps trying. If this lasts, ask your operator."
        )
    );
    Ok(())
}

#[test]
fn after_a_passed_check_the_latest_finished_sync_of_the_tenant_sets_the_status() -> R {
    let catalog = load(false)?;
    let (owner, other) = (tenant(1)?, tenant(2)?);
    let cases = [
        (
            "failed",
            SyncStatus::Failed,
            failing("The last sync failed."),
        ),
        (
            "cut",
            SyncStatus::Incomplete,
            failing("The last sync did not finish."),
        ),
        ("passed", SyncStatus::Succeeded, json!({"state": "working"})),
    ];
    let mut given = Given::default();
    let mut stored = Vec::new();
    for (source_id, status, _) in &cases {
        stored.push(github(&catalog, source_id, TOKEN)?);
        given
            .finished
            .insert(key(owner, "github", source_id), *status);
        given
            .results
            .push(result(owner, source_id, REVISION, RunOutcome::Configured));
        given.results.push(bundled_passed(owner, source_id));
    }
    stored.push(github(&catalog, "elsewhere", TOKEN)?);
    given
        .finished
        .insert(key(other, "github", "elsewhere"), SyncStatus::Failed);
    given
        .results
        .push(result(owner, "elsewhere", REVISION, RunOutcome::Configured));
    given.results.push(bundled_passed(owner, "elsewhere"));

    let rows = listed(&catalog, owner, stored, &given)?;

    for (source_id, _, expected) in cases {
        assert_eq!(
            status_of(&rows, "github", source_id),
            expected,
            "{source_id}"
        );
    }
    assert_eq!(
        status_of(&rows, "github", "elsewhere"),
        json!({"state": "working"})
    );
    Ok(())
}

#[test]
fn an_applied_revision_without_a_result_follows_the_latest_finished_sync() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;
    let mut given = Given::default();
    given
        .finished
        .insert(key(owner, "github", "applied"), SyncStatus::Failed);
    given.cron_workflows.push(sync_cron_workflow(
        owner,
        "applied",
        &[(REVISION_LABEL, REVISION)],
    )?);
    given.cron_workflows.push(cron_workflow(
        owner,
        "github-directory",
        "applied",
        &[(REVISION_LABEL, REVISION)],
        false,
    )?);
    given.cron_workflows.push(sync_cron_workflow(
        owner,
        "older",
        &[(REVISION_LABEL, OLDER_REVISION)],
    )?);
    let stored = vec![
        github(&catalog, "applied", TOKEN)?,
        github(&catalog, "older", TOKEN)?,
    ];

    let rows = listed(&catalog, owner, stored, &given)?;

    assert_eq!(
        status_of(&rows, "github", "applied"),
        failing("The last sync failed.")
    );
    assert_eq!(
        status_of(&rows, "github", "older"),
        json!({"state": "checking"})
    );
    Ok(())
}

#[test]
fn a_failed_sync_of_a_bundled_connector_fails_its_main_instance() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;
    let mut given = Given {
        health: vec![
            summary(owner, "zoom", "zoom-main", true),
            summary(owner, "zoom-joined", "zoom-main", true),
        ],
        ..Given::default()
    };
    given
        .finished
        .insert(key(owner, "zoom", "zoom-main"), SyncStatus::Succeeded);
    given
        .finished
        .insert(key(owner, "zoom-joined", "zoom-main"), SyncStatus::Failed);

    let rows = listed(&catalog, owner, Vec::new(), &given)?;

    assert_eq!(
        status_of(&rows, "zoom", "zoom-main"),
        failing("The last sync of Zoom Joined Meetings failed.")
    );
    Ok(())
}

#[test]
fn a_row_shows_plain_values_and_only_whether_each_secret_is_set() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;

    let rows = listed(
        &catalog,
        owner,
        vec![github(&catalog, "github-example", TOKEN)?],
        &Given::default(),
    )?;

    let row = find(&rows, "github", "github-example").ok_or("row")?;
    assert_eq!(row.revision.as_deref(), Some(REVISION));
    assert!(!row.read_only);
    assert_eq!(row.fields["github_organizations"], json!(["example-org"]));
    assert!(!row.fields.contains_key("github_token"));
    assert!(row.secret_fields["github_token"].set);
    assert!(!serde_json::to_string(&rows)?.contains(TOKEN));
    Ok(())
}

#[test]
fn an_instance_that_health_knows_without_a_secret_is_a_read_only_operator_instance() -> R {
    let catalog = load(false)?;
    let (owner, other) = (tenant(1)?, tenant(2)?);
    let mut given = Given {
        health: vec![
            summary(owner, "jira", "jira-main", true),
            summary(owner, "zoom", "zoom-main", true),
            summary(owner, "zoom-joined", "zoom-main", true),
            summary(owner, "jira", "removed", false),
            summary(owner, "github", "github-example", true),
            summary(other, "jira", "other-tenant", true),
        ],
        ..Given::default()
    };
    given
        .finished
        .insert(key(owner, "jira", "jira-main"), SyncStatus::Failed);

    let rows = listed(
        &catalog,
        owner,
        vec![github(&catalog, "github-example", TOKEN)?],
        &given,
    )?;

    let names: Vec<(&str, &str)> = rows
        .iter()
        .map(|row| (row.connector.as_str(), row.source_id.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("github", "github-example"),
            ("jira", "jira-main"),
            ("zoom", "zoom-main")
        ]
    );
    let jira = find(&rows, "jira", "jira-main").ok_or("jira")?;
    assert_eq!(jira.managed_by, ManagedBy::Operator);
    assert!(jira.read_only);
    assert_eq!(jira.revision, None);
    assert_eq!(
        status_of(&rows, "jira", "jira-main"),
        failing("The last sync failed.")
    );
    assert_eq!(
        status_of(&rows, "zoom", "zoom-main"),
        json!({"state": "working"})
    );
    assert_eq!(
        find(&rows, "zoom", "zoom-main").ok_or("zoom")?.bundled,
        ["zoom-joined"]
    );
    Ok(())
}

#[test]
fn a_bundled_connector_without_its_main_instance_is_an_operator_instance_of_its_own() -> R {
    let catalog = load(false)?;
    let (owner, other) = (tenant(1)?, tenant(2)?);
    let given = Given {
        health: vec![
            summary(owner, "github-directory", "saved", true),
            summary(owner, "github", "operated", true),
            summary(owner, "github-directory", "operated", true),
            summary(owner, "github-directory", "removing", true),
            summary(owner, "github", "alone", false),
            summary(other, "github", "alone", true),
            summary(owner, "github-directory", "alone", true),
        ],
        runs: vec![Instance::parse("github", "removing")?],
        ..Given::default()
    };
    let stored = || Ok::<_, Box<dyn std::error::Error>>(vec![github(&catalog, "saved", TOKEN)?]);

    let rows = listed(&catalog, owner, stored()?, &given)?;
    let statuses = statuses(&catalog, owner, stored()?, &facts(&given)?);

    let names: Vec<(&str, &str)> = rows
        .iter()
        .map(|row| (row.connector.as_str(), row.source_id.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("github", "operated"),
            ("github", "saved"),
            ("github-directory", "alone"),
        ]
    );
    let alone = find(&rows, "github-directory", "alone").ok_or("alone")?;
    assert_eq!(alone.managed_by, ManagedBy::Operator);
    assert!(alone.read_only);
    let with_status: Vec<&str> = statuses
        .iter()
        .filter(|status| status.connector == "github-directory")
        .map(|status| status.source_id.as_str())
        .collect();
    assert_eq!(with_status, ["operated", "saved", "alone"]);
    Ok(())
}

#[test]
fn an_instance_the_api_deleted_is_not_listed_while_reconcile_removes_it() -> R {
    let catalog = load(false)?;
    let (owner, other) = (tenant(1)?, tenant(2)?);
    let given = Given {
        health: vec![
            summary(owner, "github", "run", true),
            summary(owner, "github", "labelled", true),
            summary(owner, "github", "labelled-elsewhere", true),
            summary(owner, "jira", "jira-main", true),
            summary(other, "github", "run", true),
        ],
        runs: vec![Instance::parse("github", "run")?],
        cron_workflows: vec![
            sync_cron_workflow(owner, "labelled", &[(MANAGED_BY_LABEL, "connectors-api")])?,
            sync_cron_workflow(
                other,
                "labelled-elsewhere",
                &[(MANAGED_BY_LABEL, "connectors-api")],
            )?,
        ],
        ..Given::default()
    };

    let rows = listed(&catalog, owner, Vec::new(), &given)?;

    let names: Vec<(&str, &str)> = rows
        .iter()
        .map(|row| (row.connector.as_str(), row.source_id.as_str()))
        .collect();
    assert_eq!(
        names,
        [("github", "labelled-elsewhere"), ("jira", "jira-main")]
    );
    Ok(())
}

#[test]
fn a_bundled_connector_outlives_its_deleted_main_only_with_a_sync_job_that_the_api_did_not_make()
-> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;
    let api = [(MANAGED_BY_LABEL, "connectors-api")];
    for (case, job, expected) in [
        ("the job of its own Secret", Some(&[][..]), 1),
        ("the job of the Secret of its main", Some(&api[..]), 0),
        ("no job", None, 0),
    ] {
        let job = job
            .map(|labels| cron_workflow(owner, "github-directory", "deleted", labels, false))
            .transpose()?;
        let given = Given {
            health: vec![
                summary(owner, "github", "deleted", true),
                summary(owner, "github-directory", "deleted", true),
            ],
            runs: vec![Instance::parse("github", "deleted")?],
            cron_workflows: job.into_iter().collect(),
            ..Given::default()
        };

        let rows = listed(&catalog, owner, Vec::new(), &given)?;

        assert_eq!(rows.len(), expected, "{case}: {rows:?}");
        assert!(
            rows.iter()
                .all(|row| row.connector == "github-directory" && row.read_only),
            "{case}: {rows:?}"
        );
    }
    Ok(())
}

#[test]
fn a_bundled_connector_reads_its_own_sync_job() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;
    let given = Given {
        health: vec![
            summary(owner, "zoom", "zoom-main", true),
            summary(owner, "zoom-joined", "zoom-main", true),
        ],
        cron_workflows: vec![cron_workflow(owner, "zoom-joined", "zoom-main", &[], true)?],
        ..Given::default()
    };

    let statuses = statuses(&catalog, owner, Vec::new(), &facts(&given)?);

    assert_eq!(
        decision_of(&statuses, "zoom"),
        Some(Decision {
            condition: Condition {
                connection: Connection::Confirmed,
                pause: None,
            },
            status: Status::Working,
            actions: vec![],
        })
    );
    assert_eq!(
        decision_of(&statuses, "zoom-joined"),
        Some(Decision {
            condition: Condition {
                connection: Connection::Confirmed,
                pause: Some(PauseCause::Operator),
            },
            status: Status::Paused {
                cause: PauseCause::Operator,
            },
            actions: vec![Action::Pause],
        })
    );
    Ok(())
}

#[test]
fn a_failed_check_of_a_bundled_connector_is_the_connection_of_every_row_on_its_secret() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;
    let given = Given {
        results: vec![
            result(owner, "main", REVISION, RunOutcome::Configured),
            RunResult {
                outcome: refused(),
                ..bundled_passed(owner, "main")
            },
        ],
        ..Given::default()
    };
    let expected = json!({"state": "failed", "reason": REFUSED, "part": "GitHub Directory"});

    let listed = listed(
        &catalog,
        owner,
        vec![github(&catalog, "main", TOKEN)?],
        &given,
    )?;
    let stored = vec![github(&catalog, "main", TOKEN)?];
    let statuses = statuses(&catalog, owner, stored, &facts(&given)?);

    let row = find(&listed, "github", "main").ok_or("row")?;
    assert_eq!(serde_json::to_value(&row.condition.connection)?, expected);
    for connector in ["github", "github-directory"] {
        let decision = decision_of(&statuses, connector).ok_or(connector)?;
        assert_eq!(
            serde_json::to_value(&decision.condition.connection)?,
            expected,
            "{connector}"
        );
    }
    Ok(())
}

#[test]
fn a_bundled_connector_reads_only_its_own_finished_sync() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;
    let mut given = Given {
        health: vec![
            summary(owner, "zoom", "zoom-main", true),
            summary(owner, "zoom-joined", "zoom-main", true),
        ],
        ..Given::default()
    };
    given
        .finished
        .insert(key(owner, "zoom", "zoom-main"), SyncStatus::Failed);
    given.finished.insert(
        key(owner, "zoom-joined", "zoom-main"),
        SyncStatus::Succeeded,
    );

    let statuses = statuses(&catalog, owner, Vec::new(), &facts(&given)?);
    let status_of = |connector| decision_of(&statuses, connector).map(|decision| decision.status);

    assert_eq!(status_of("zoom-joined"), Some(Status::Working));
    assert_eq!(
        status_of("zoom"),
        Some(Status::Failing {
            reason: "The last sync failed.".to_owned(),
        })
    );
    Ok(())
}

#[test]
fn the_finished_syncs_are_read_for_each_bundled_connector_too() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;
    let stored = [github(&catalog, "github-example", TOKEN)?];
    let health = [summary(owner, "zoom", "zoom-main", true)];

    let keys = sync_parts(&catalog, owner, &stored, &health, &[], &[]);

    assert_eq!(
        keys,
        [
            ("github", "github-example"),
            ("github-directory", "github-example"),
            ("zoom", "zoom-main"),
            ("zoom-joined", "zoom-main"),
        ]
    );
    Ok(())
}

#[test]
fn the_finished_syncs_are_read_only_for_the_instances_that_the_answer_lists() -> R {
    let catalog = load(false)?;
    let (owner, other) = (tenant(1)?, tenant(2)?);
    let stored = [github(&catalog, "github-example", TOKEN)?];
    let health = [
        summary(owner, "github", "github-example", true),
        summary(owner, "zoom", "zoom-main", true),
        summary(owner, "zoom-joined", "zoom-main", true),
        summary(owner, "jira", "removed", false),
        summary(owner, "github", "run", true),
        summary(other, "jira", "jira-main", true),
    ];
    let runs = [Instance::parse("github", "run")?];

    let keys = sync_parts(&catalog, owner, &stored, &health, &runs, &[]);

    assert_eq!(
        keys,
        [
            ("github", "github-example"),
            ("github-directory", "github-example"),
            ("zoom", "zoom-main"),
            ("zoom-joined", "zoom-main"),
        ]
    );
    Ok(())
}
