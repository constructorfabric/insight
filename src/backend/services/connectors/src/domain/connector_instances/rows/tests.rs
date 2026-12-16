use serde_json::json;
use uuid::Uuid;

use super::rows;
use crate::domain::connector_catalog::{ConnectorCatalog, load};
use crate::domain::connector_health::{ConnectorSummary, InstanceKey, LastSync, SyncStatus};
use crate::domain::connector_instances::dto::{ConnectorInstance, InstanceState};
use crate::domain::connector_instances::store::Stored;
use crate::domain::connector_instances::{Fields, ManagedBy, Revision, StoredData};
use crate::domain::connector_schedules::{Instance, Tenant};

type R = Result<(), Box<dyn std::error::Error>>;

const TOKEN: &str = "example-github-token";

fn tenant(id: u128) -> Result<Tenant, &'static str> {
    Tenant::parse(Uuid::from_u128(id)).ok_or("tenant")
}

fn github(
    catalog: &ConnectorCatalog,
    source_id: &str,
) -> Result<Stored, Box<dyn std::error::Error>> {
    let entry = catalog.entry("github").ok_or("github")?;
    let form = json!({
        "github_token": TOKEN,
        "github_organizations": ["example-org"],
        "github_start_date": "2026-01-15",
    });
    let data = Fields::validate(entry, form.as_object().ok_or("form")?)
        .map_err(|v| format!("{v:?}"))?
        .encode();
    Ok(Stored {
        instance: Instance::parse("github", source_id)?,
        display_name: "Example".to_owned(),
        managed_by: ManagedBy::ConnectorsApi,
        data: StoredData::new(data.entries().clone()),
        revision: Revision::new("7".to_owned()),
        created_by: None,
        created_at: None,
        updated_by: None,
        updated_at: None,
    })
}

fn summary(
    tenant: Tenant,
    connector: &str,
    source_id: &str,
    configured: bool,
    last: Option<SyncStatus>,
) -> ConnectorSummary {
    ConnectorSummary {
        instance: InstanceKey {
            connector: connector.to_owned(),
            tenant_id: tenant.to_string(),
            source_id: source_id.to_owned(),
        },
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

fn find<'a>(
    rows: &'a [ConnectorInstance],
    connector: &str,
    source_id: &str,
) -> Option<&'a ConnectorInstance> {
    rows.iter()
        .find(|row| row.connector == connector && row.source_id == source_id)
}

#[test]
fn an_instance_is_pending_until_health_records_it_as_configured() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;
    let health = [
        summary(
            owner,
            "github",
            "configured",
            true,
            Some(SyncStatus::Succeeded),
        ),
        summary(owner, "github", "never-ran", true, None),
        summary(owner, "github", "failing", true, Some(SyncStatus::Failed)),
        summary(
            owner,
            "github",
            "incomplete",
            true,
            Some(SyncStatus::Incomplete),
        ),
        summary(
            owner,
            "github",
            "unconfigured",
            false,
            Some(SyncStatus::Succeeded),
        ),
    ];
    let stored = [
        "configured",
        "never-ran",
        "failing",
        "incomplete",
        "unconfigured",
        "new",
    ]
    .into_iter()
    .map(|source_id| github(&catalog, source_id))
    .collect::<Result<Vec<_>, _>>()?;

    let rows = rows(&catalog, owner, stored, &health);

    for (source_id, state) in [
        ("configured", InstanceState::Configured),
        ("never-ran", InstanceState::Configured),
        ("failing", InstanceState::Failing),
        ("incomplete", InstanceState::Failing),
        ("unconfigured", InstanceState::Pending),
        ("new", InstanceState::Pending),
    ] {
        let row = find(&rows, "github", source_id).ok_or(source_id)?;
        assert_eq!(row.state, state, "{source_id}");
        assert_eq!(
            row.reason.is_some(),
            state == InstanceState::Failing,
            "{source_id}"
        );
    }
    Ok(())
}

#[test]
fn a_row_shows_plain_values_and_only_whether_each_secret_is_set() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;

    let rows = rows(
        &catalog,
        owner,
        vec![github(&catalog, "github-example")?],
        &[],
    );

    let row = find(&rows, "github", "github-example").ok_or("row")?;
    assert_eq!(row.revision.as_deref(), Some("7"));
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
        vec![github(&catalog, "github-example")?],
        &health,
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
fn a_failure_sentence_of_the_service_is_shown_whole_whatever_the_secret() -> R {
    let catalog = load(false)?;
    let owner = tenant(1)?;
    let entry = catalog.entry("github").ok_or("github")?;
    for token in ["a", "sync", "The last sync failed."] {
        let form = json!({
            "github_token": token,
            "github_organizations": ["example-org"],
            "github_start_date": "2026-01-15",
        });
        let data = Fields::validate(entry, form.as_object().ok_or("form")?)
            .map_err(|v| format!("{v:?}"))?
            .encode();
        let mut stored = github(&catalog, "failing")?;
        stored.data = StoredData::new(data.entries().clone());
        let health = [summary(
            owner,
            "github",
            "failing",
            true,
            Some(SyncStatus::Failed),
        )];

        let rows = rows(&catalog, owner, vec![stored], &health);

        let row = find(&rows, "github", "failing").ok_or("row")?;
        assert_eq!(
            row.reason.as_deref(),
            Some("The last sync failed."),
            "{token:?}"
        );
    }
    Ok(())
}
