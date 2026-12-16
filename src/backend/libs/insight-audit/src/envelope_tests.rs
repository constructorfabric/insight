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

#[test]
fn action_and_outcome_wire_names_stay_stable() -> R {
    for (action, wire) in [
        (Action::Login, "login"),
        (Action::Logout, "logout"),
        (Action::SessionRefresh, "session_refresh"),
        (Action::SessionRevoke, "session_revoke"),
        (Action::BackChannelLogout, "back_channel_logout"),
        (Action::IdpRefreshInvalidGrant, "idp_refresh_invalid_grant"),
        (Action::ServiceTokenIssued, "service_token_issued"),
        (Action::McpAuthorization, "mcp_authorization"),
        (Action::McpTokenIssued, "mcp_token_issued"),
        (Action::McpTokenRefreshed, "mcp_token_refreshed"),
        (Action::ApiTokenCreated, "api_token_created"),
        (Action::ApiTokenRevoked, "api_token_revoked"),
    ] {
        assert_eq!(action.as_str(), wire, "as_str changed for {action:?}");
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
