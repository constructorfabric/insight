use std::error::Error;

use super::*;

type R = Result<(), Box<dyn Error>>;

const TENANT_A: &str = "00000000-0000-4000-8000-00000000000a";

fn at() -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339("2026-01-02T03:04:05.678Z")
        .map(|t| t.with_timezone(&chrono::Utc))
        .unwrap_or_default()
}

fn full_event(tenant: TenantId) -> Event {
    Event::new(
        tenant,
        Action::Login,
        Outcome::Success,
        Actor::person("p-1").from_client("192.0.2.1", "agent/1"),
        Target::new("session", "s-1"),
    )
    .impersonator(Some(Impersonator {
        person_id: "admin-1".to_owned(),
    }))
    .request_id("req-1")
    .details(serde_json::json!({ "method": "oidc" }))
}

#[test]
fn an_envelope_survives_a_json_round_trip() -> R {
    let tenant = TenantId::parse(TENANT_A)?;
    let envelope = full_event(tenant).into_envelope("authenticator", Uuid::now_v7(), at());

    let wire = serde_json::to_vec(&envelope)?;
    let back: Envelope = serde_json::from_slice(&wire)?;

    assert_eq!(back, envelope);
    Ok(())
}

#[test]
fn the_wire_shape_is_v1() -> R {
    let tenant = TenantId::parse(TENANT_A)?;
    let event_id = Uuid::now_v7();
    let envelope = full_event(tenant).into_envelope("authenticator", event_id, at());

    let json = serde_json::to_value(&envelope)?;

    assert_eq!(
        json,
        serde_json::json!({
            "schema": "insight.audit.event.v1",
            "event_id": event_id.to_string(),
            "timestamp": "2026-01-02T03:04:05.678Z",
            "tenant_id": TENANT_A,
            "service": "authenticator",
            "category": "auth",
            "action": "login",
            "outcome": "success",
            "actor": { "type": "person", "id": "p-1", "ip": "192.0.2.1", "user_agent": "agent/1" },
            "impersonator": { "person_id": "admin-1" },
            "target": { "type": "session", "id": "s-1" },
            "request_id": "req-1",
            "details": { "method": "oidc" },
        })
    );
    Ok(())
}

#[test]
fn an_event_without_a_request_id_uses_its_event_id() -> R {
    let event_id = Uuid::now_v7();
    let envelope = Event::new(
        TenantId::parse(TENANT_A)?,
        Action::Logout,
        Outcome::Success,
        Actor::anonymous().from_client("", ""),
        Target::new("session", ""),
    )
    .request_id("")
    .into_envelope("authenticator", event_id, at());

    assert_eq!(envelope.request_id, event_id.to_string());
    assert_eq!(
        envelope.actor.ip, None,
        "an empty ip stays out of the event"
    );
    assert_eq!(envelope.impersonator, None);
    Ok(())
}

#[test]
fn a_tenant_is_never_empty_nil_or_malformed() {
    for raw in [
        "",
        "  ",
        "00000000-0000-0000-0000-000000000000",
        "not-a-uuid",
    ] {
        assert_eq!(
            TenantId::parse(raw),
            Err(MissingTenant),
            "should reject: {raw:?}"
        );
    }
    assert_eq!(TenantId::try_from(Uuid::nil()), Err(MissingTenant));
}

#[test]
fn an_envelope_with_no_tenant_does_not_parse() -> R {
    let tenant = TenantId::parse(TENANT_A)?;
    let envelope = full_event(tenant).into_envelope("authenticator", Uuid::now_v7(), at());
    let mut json = serde_json::to_value(&envelope)?;

    for bad in [
        serde_json::json!(""),
        serde_json::json!("00000000-0000-0000-0000-000000000000"),
        serde_json::Value::Null,
    ] {
        json["tenant_id"] = bad.clone();
        assert!(
            serde_json::from_value::<Envelope>(json.clone()).is_err(),
            "should reject tenant_id {bad}"
        );
    }
    Ok(())
}

const ACTIONS: [(Action, &str, Category); 66] = [
    (Action::Login, "login", Category::Auth),
    (Action::Logout, "logout", Category::Auth),
    (Action::SessionRefresh, "session_refresh", Category::Auth),
    (Action::SessionRevoke, "session_revoke", Category::Auth),
    (
        Action::BackChannelLogout,
        "back_channel_logout",
        Category::Auth,
    ),
    (
        Action::IdpRefreshInvalidGrant,
        "idp_refresh_invalid_grant",
        Category::Auth,
    ),
    (
        Action::ServiceTokenIssued,
        "service_token_issued",
        Category::Auth,
    ),
    (
        Action::McpAuthorization,
        "mcp_authorization",
        Category::Auth,
    ),
    (Action::McpTokenIssued, "mcp_token_issued", Category::Auth),
    (
        Action::McpTokenRefreshed,
        "mcp_token_refreshed",
        Category::Auth,
    ),
    (Action::ApiTokenCreated, "api_token_created", Category::Auth),
    (Action::ApiTokenRevoked, "api_token_revoked", Category::Auth),
    (Action::RoleCreated, "role_created", Category::Admin),
    (Action::RoleDeleted, "role_deleted", Category::Admin),
    (
        Action::PersonRoleCreated,
        "person_role_created",
        Category::Admin,
    ),
    (
        Action::PersonRoleDeleted,
        "person_role_deleted",
        Category::Admin,
    ),
    (
        Action::VisibilityCreated,
        "visibility_created",
        Category::Admin,
    ),
    (
        Action::VisibilityDeleted,
        "visibility_deleted",
        Category::Admin,
    ),
    (Action::IdentityBound, "identity_bound", Category::Admin),
    (Action::IdentityMerged, "identity_merged", Category::Admin),
    (
        Action::IdentityDetached,
        "identity_detached",
        Category::Admin,
    ),
    (
        Action::IdentityExcluded,
        "identity_excluded",
        Category::Admin,
    ),
    (Action::ScheduleSaved, "schedule_saved", Category::Admin),
    (Action::ScheduleDeleted, "schedule_deleted", Category::Admin),
    (
        Action::ScheduleSuspensionSaved,
        "schedule_suspension_saved",
        Category::Admin,
    ),
    (
        Action::ScheduleResourcesSaved,
        "schedule_resources_saved",
        Category::Admin,
    ),
    (Action::SyncStarted, "sync_started", Category::Admin),
    (Action::SyncCancelled, "sync_cancelled", Category::Admin),
    (
        Action::ConnectorInstanceCreated,
        "connector_instance_created",
        Category::Admin,
    ),
    (
        Action::ConnectorInstanceUpdated,
        "connector_instance_updated",
        Category::Admin,
    ),
    (
        Action::ConnectorInstanceDeleted,
        "connector_instance_deleted",
        Category::Admin,
    ),
    (
        Action::AiSettingsSaved,
        "ai_settings_saved",
        Category::Admin,
    ),
    (
        Action::AiSettingsDeleted,
        "ai_settings_deleted",
        Category::Admin,
    ),
    (
        Action::AiContextCreated,
        "ai_context_created",
        Category::Admin,
    ),
    (
        Action::AiContextUpdated,
        "ai_context_updated",
        Category::Admin,
    ),
    (
        Action::AiContextDeleted,
        "ai_context_deleted",
        Category::Admin,
    ),
    (
        Action::DefinitionCreated,
        "definition_created",
        Category::Content,
    ),
    (
        Action::DefinitionUpdated,
        "definition_updated",
        Category::Content,
    ),
    (
        Action::DefinitionDeleted,
        "definition_deleted",
        Category::Content,
    ),
    (Action::FolderCreated, "folder_created", Category::Content),
    (Action::FolderUpdated, "folder_updated", Category::Content),
    (Action::FolderDeleted, "folder_deleted", Category::Content),
    (
        Action::FolderDashboardAdded,
        "folder_dashboard_added",
        Category::Content,
    ),
    (
        Action::FolderDashboardRemoved,
        "folder_dashboard_removed",
        Category::Content,
    ),
    (Action::GrantSaved, "grant_saved", Category::Content),
    (Action::GrantDeleted, "grant_deleted", Category::Content),
    (
        Action::OwnerTransferred,
        "owner_transferred",
        Category::Content,
    ),
    (
        Action::DashboardTagsSaved,
        "dashboard_tags_saved",
        Category::Content,
    ),
    (Action::PinCreated, "pin_created", Category::Content),
    (Action::PinDeleted, "pin_deleted", Category::Content),
    (Action::DatasetSaved, "dataset_saved", Category::Admin),
    (Action::DatasetDeleted, "dataset_deleted", Category::Admin),
    (
        Action::DatasetRecordsIngested,
        "dataset_records_ingested",
        Category::Admin,
    ),
    (Action::AlertCreated, "alert_created", Category::Admin),
    (Action::AlertUpdated, "alert_updated", Category::Admin),
    (Action::AlertDeleted, "alert_deleted", Category::Admin),
    (Action::AlertEnabled, "alert_enabled", Category::Admin),
    (Action::AlertDisabled, "alert_disabled", Category::Admin),
    (
        Action::ScoringConfigSaved,
        "scoring_config_saved",
        Category::Admin,
    ),
    (
        Action::ScoringRunPublished,
        "scoring_run_published",
        Category::Admin,
    ),
    (
        Action::ScoringRoleCreated,
        "scoring_role_created",
        Category::Admin,
    ),
    (
        Action::ScoringRoleUpdated,
        "scoring_role_updated",
        Category::Admin,
    ),
    (
        Action::ScoringRoleDeleted,
        "scoring_role_deleted",
        Category::Admin,
    ),
    (
        Action::ScoringRuleSaved,
        "scoring_rule_saved",
        Category::Admin,
    ),
    (
        Action::ScoringPersonRoleSaved,
        "scoring_person_role_saved",
        Category::Admin,
    ),
    (
        Action::ScoringPersonRoleDeleted,
        "scoring_person_role_deleted",
        Category::Admin,
    ),
];

#[test]
fn action_wire_names_and_categories_stay_stable() -> R {
    for (action, wire, category) in ACTIONS {
        assert_eq!(action.as_str(), wire, "as_str changed for {action:?}");
        assert_eq!(
            action.category(),
            category,
            "category changed for {action:?}"
        );
        assert_eq!(
            serde_json::to_value(action)?,
            wire,
            "serde name changed for {action:?}"
        );
    }
    for (outcome, wire) in [(Outcome::Success, "success"), (Outcome::Failure, "failure")] {
        assert_eq!(outcome.as_str(), wire, "as_str changed for {outcome:?}");
        assert_eq!(serde_json::to_value(outcome)?, wire);
    }
    Ok(())
}
