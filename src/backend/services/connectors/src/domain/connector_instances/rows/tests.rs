use chrono::{DateTime, Duration, Utc};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use serde_json::json;
use uuid::Uuid;

use super::rows;
use crate::domain::connector_catalog::{ConnectorCatalog, load};
use crate::domain::connector_health::{
    ConnectorSummary, InstanceKey, LastSync, RunOutcome, RunResult, SyncStatus,
};
use crate::domain::connector_instances::dto::{ConnectorInstance, InstanceState};
use crate::domain::connector_instances::store::Stored;
use crate::domain::connector_instances::{Fields, ManagedBy, Revision, StoredData};
use crate::domain::connector_schedules::{Instance, Tenant};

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

fn checked_at() -> Result<DateTime<Utc>, chrono::ParseError> {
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
        created_at: None,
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

fn summary(
    tenant: Tenant,
    connector: &str,
    source_id: &str,
    configured: bool,
    last: Option<SyncStatus>,
) -> ConnectorSummary {
    ConnectorSummary {
        instance: key(tenant, connector, source_id),
        configured,
        schedule: None,
        last_sync: last.map(|status| LastSync {
            job_id: "1".to_owned(),
            status,
            started_at: None,
            job_updated_at: None,
            duration_ms: None,
            records_reported: None,
        }),
    }
}

fn synced(
    tenant: Tenant,
    source_id: &str,
    status: SyncStatus,
    ended: DateTime<Utc>,
) -> ConnectorSummary {
    let mut summary = summary(tenant, "github", source_id, true, Some(status));
    if let Some(sync) = summary.last_sync.as_mut() {
        sync.job_updated_at = Some(ended);
    }
    summary
}

fn result(tenant: Tenant, source_id: &str, revision: &str, outcome: RunOutcome) -> RunResult {
    RunResult {
        instance: key(tenant, "github", source_id),
        revision: revision.to_owned(),
        outcome,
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
) -> Result<ObjectMeta, Box<dyn std::error::Error>> {
    let mut all = json!({
        "insight.cyberfabric.com/tenant": tenant.to_string(),
        "insight.cyberfabric.com/connector": "github",
        "insight.cyberfabric.com/source-id": source_id,
    });
    for (key, value) in labels {
        all[*key] = json!(value);
    }
    Ok(serde_json::from_value(json!({
        "name": Instance::parse("github", source_id)?.workflow_name(tenant)?,
        "labels": all,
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
    let results = [
        result(owner, "stale-pass", OLDER_REVISION, RunOutcome::Configured),
        result(owner, "stale-failure", OLDER_REVISION, refused()),
        result(owner, "working", REVISION, RunOutcome::Configured),
        result(owner, "failing", REVISION, refused()),
    ];
    let cases = [
        ("checking", InstanceState::Pending, None),
        ("stale-pass", InstanceState::Pending, None),
        ("stale-failure", InstanceState::Pending, None),
        ("working", InstanceState::Configured, None),
        ("failing", InstanceState::Failing, Some(REFUSED)),
    ];
    let stored = cases
        .iter()
        .map(|(source_id, _, _)| github(&catalog, source_id, TOKEN))
        .collect::<Result<Vec<_>, _>>()?;

    let rows = rows(&catalog, owner, stored, &[], &results, &[], &[]);

    for (source_id, state, reason) in cases {
        let row = find(&rows, "github", source_id).ok_or(source_id)?;
        assert_eq!(row.state, state, "{source_id}");
        assert_eq!(row.reason.as_deref(), reason, "{source_id}");
    }
    Ok(())
}

#[test]
fn a_result_of_another_tenant_never_sets_the_state() -> R {
    let catalog = load(false)?;
    let (owner, other) = (tenant(1)?, tenant(2)?);
    let results = [result(other, "shared", REVISION, refused())];

    let rows = rows(
        &catalog,
        owner,
        vec![github(&catalog, "shared", TOKEN)?],
        &[],
        &results,
        &[],
        &[],
    );

    let row = find(&rows, "github", "shared").ok_or("row")?;
    assert_eq!(row.state, InstanceState::Pending);
    assert_eq!(row.reason, None);
    Ok(())
}

#[test]
fn after_a_passed_check_the_latest_sync_sets_the_state() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;
    let checked = checked_at()?;
    let cases = [
        (
            "failed-before",
            SyncStatus::Failed,
            -1,
            InstanceState::Failing,
            Some("The last sync failed."),
        ),
        (
            "failed-after",
            SyncStatus::Failed,
            1,
            InstanceState::Failing,
            Some("The last sync failed."),
        ),
        (
            "cut-after",
            SyncStatus::Incomplete,
            1,
            InstanceState::Failing,
            Some("The last sync did not finish."),
        ),
        (
            "passed-after",
            SyncStatus::Succeeded,
            1,
            InstanceState::Configured,
            None,
        ),
    ];
    let mut stored = Vec::new();
    let mut health = Vec::new();
    let mut results = Vec::new();
    for (source_id, status, hours, _, _) in &cases {
        stored.push(github(&catalog, source_id, TOKEN)?);
        health.push(synced(
            owner,
            source_id,
            *status,
            checked + Duration::hours(*hours),
        ));
        results.push(result(owner, source_id, REVISION, RunOutcome::Configured));
    }

    let rows = rows(&catalog, owner, stored, &health, &results, &[], &[]);

    for (source_id, _, _, state, reason) in cases {
        let row = find(&rows, "github", source_id).ok_or(source_id)?;
        assert_eq!(row.state, state, "{source_id}");
        assert_eq!(row.reason.as_deref(), reason, "{source_id}");
    }
    Ok(())
}

#[test]
fn an_applied_revision_without_a_result_follows_the_latest_sync() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;
    let cases = [
        (
            "failed",
            SyncStatus::Failed,
            InstanceState::Failing,
            Some("The last sync failed."),
        ),
        (
            "passed",
            SyncStatus::Succeeded,
            InstanceState::Configured,
            None,
        ),
    ];
    let mut stored = Vec::new();
    let mut health = Vec::new();
    let mut cron_workflows = Vec::new();
    for (source_id, status, _, _) in &cases {
        stored.push(github(&catalog, source_id, TOKEN)?);
        health.push(synced(owner, source_id, *status, checked_at()?));
        cron_workflows.push(sync_cron_workflow(
            owner,
            source_id,
            &[(REVISION_LABEL, REVISION)],
        )?);
    }

    let rows = rows(&catalog, owner, stored, &health, &[], &[], &cron_workflows);

    for (source_id, _, state, reason) in cases {
        let row = find(&rows, "github", source_id).ok_or(source_id)?;
        assert_eq!(row.state, state, "{source_id}");
        assert_eq!(row.reason.as_deref(), reason, "{source_id}");
    }
    Ok(())
}

#[test]
fn a_reported_reason_is_cut_to_1000_characters_and_never_blank() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;
    let long = "é".repeat(5000);
    let results = [
        result(
            owner,
            "long",
            REVISION,
            RunOutcome::CheckFailed {
                reason: long.clone(),
            },
        ),
        result(
            owner,
            "blank",
            REVISION,
            RunOutcome::CheckFailed {
                reason: " ".to_owned(),
            },
        ),
    ];
    let stored = vec![
        github(&catalog, "long", TOKEN)?,
        github(&catalog, "blank", TOKEN)?,
    ];

    let rows = rows(&catalog, owner, stored, &[], &results, &[], &[]);

    let long_reason = find(&rows, "github", "long")
        .and_then(|row| row.reason.as_deref())
        .ok_or("long")?;
    assert_eq!(long_reason, &long[..2000]);
    let blank = find(&rows, "github", "blank").ok_or("blank")?;
    assert_eq!(blank.state, InstanceState::Failing);
    assert_eq!(
        blank.reason.as_deref(),
        Some("The connection check failed.")
    );
    Ok(())
}

#[test]
fn a_row_shows_plain_values_and_only_whether_each_secret_is_set() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;

    let rows = rows(
        &catalog,
        owner,
        vec![github(&catalog, "github-example", TOKEN)?],
        &[],
        &[],
        &[],
        &[],
    );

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
    let health = [
        summary(owner, "jira", "jira-main", true, Some(SyncStatus::Failed)),
        summary(owner, "zoom", "zoom-main", true, None),
        summary(owner, "zoom-joined", "zoom-main", true, None),
        summary(owner, "jira", "removed", false, Some(SyncStatus::Succeeded)),
        summary(owner, "github", "github-example", true, None),
        summary(other, "jira", "other-tenant", true, None),
    ];

    let rows = rows(
        &catalog,
        owner,
        vec![github(&catalog, "github-example", TOKEN)?],
        &health,
        &[],
        &[],
        &[],
    );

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
    assert_eq!(jira.state, InstanceState::Failing);
    assert_eq!(
        find(&rows, "zoom", "zoom-main").ok_or("zoom")?.bundled,
        ["zoom-joined"]
    );
    Ok(())
}

#[test]
fn an_instance_the_api_deleted_is_not_listed_while_reconcile_removes_it() -> R {
    let catalog = load(false)?;
    let (owner, other) = (tenant(1)?, tenant(2)?);
    let health = [
        summary(owner, "github", "run", true, Some(SyncStatus::Succeeded)),
        summary(owner, "github", "labelled", true, None),
        summary(owner, "github", "labelled-elsewhere", true, None),
        summary(owner, "jira", "jira-main", true, None),
        summary(other, "github", "run", true, None),
    ];
    let api_runs = [Instance::parse("github", "run")?];
    let cron_workflows = [
        sync_cron_workflow(owner, "labelled", &[(MANAGED_BY_LABEL, "connectors-api")])?,
        sync_cron_workflow(
            other,
            "labelled-elsewhere",
            &[(MANAGED_BY_LABEL, "connectors-api")],
        )?,
    ];

    let rows = rows(
        &catalog,
        owner,
        Vec::new(),
        &health,
        &[],
        &api_runs,
        &cron_workflows,
    );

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
