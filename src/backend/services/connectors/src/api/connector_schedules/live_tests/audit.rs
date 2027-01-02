use insight_audit::{Action, Category, Envelope, Outcome, Record};
use sea_orm::ConnectionTrait;

use super::*;
use crate::infra::cluster_stub::{Scenario, Stub};
use crate::test_support::{audited_caller, drain};

const TENANT_A: Uuid = Uuid::from_u128(0xa000_0000_0000_4000_8000_0000_0000_00a1);
const TENANT_B: Uuid = Uuid::from_u128(0xb000_0000_0000_4000_8000_0000_0000_00b2);
const PERSON_A: Uuid = Uuid::from_u128(0xa000_0000_0000_4000_8000_0000_0000_0a01);
const PERSON_B: Uuid = Uuid::from_u128(0xb000_0000_0000_4000_8000_0000_0000_0b02);

async fn admin(
    db: &DatabaseConnection,
    history: &Mock,
    tenant: Uuid,
    ctx: toolkit_security::SecurityContext,
    connector: &str,
    audit: &insight_audit::Emitter,
) -> Result<Harness, Box<dyn std::error::Error>> {
    let workflow = Stub::start_in(
        crate::domain::connector_schedules::Tenant::parse(tenant).ok_or("nil tenant")?,
        Scenario::Accept,
        connector,
        "main",
    )
    .await?;
    let cluster = workflow.cluster.clone();
    harness_with_audit(
        db.clone(),
        history.url(),
        ctx,
        true,
        workflow,
        cluster,
        audit.clone(),
    )
    .await
}

async fn call(
    h: &Harness,
    history: &Mock,
    method: &str,
    uri: &str,
    revision: &str,
    body_json: &Value,
) -> Result<(StatusCode, Value), Box<dyn std::error::Error>> {
    history.add(handlers::provide([configured_instance_record()]));
    let mut request = request(method, uri, Some(revision), body_json)?;
    request
        .headers_mut()
        .insert("x-request-id", "corr-audit".parse()?);
    let response = h.app.clone().oneshot(request).await?;
    Ok((response.status(), body(response).await?))
}

/// Runs every schedule write of one tenant and returns the revision of each success.
async fn write_all(
    h: &Harness,
    history: &Mock,
    uri: &str,
) -> Result<Vec<(Action, u64)>, Box<dyn std::error::Error>> {
    let mut done = Vec::new();
    let (status, saved) = call(
        h,
        history,
        "PUT",
        uri,
        "\"0\"",
        &json!({"crons": ["0 3 * * *"]}),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{saved}");
    done.push((
        Action::ScheduleSaved,
        saved["revision"].as_u64().ok_or("revision")?,
    ));

    let (status, stale) = call(
        h,
        history,
        "PUT",
        uri,
        "\"0\"",
        &json!({"crons": ["0 4 * * *"]}),
    )
    .await?;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED, "{stale}");

    let (status, patched) = call(
        h,
        history,
        "PATCH",
        uri,
        &format!("\"{}\"", saved["revision"]),
        &json!({"dbt_query_memory_bytes": 5_368_709_120_u64}),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{patched}");
    done.push((
        Action::ScheduleResourcesSaved,
        patched["revision"].as_u64().ok_or("revision")?,
    ));

    let (status, paused) = call(
        h,
        history,
        "PUT",
        &format!("{uri}/suspension"),
        "\"suspend-0\"",
        &json!({"suspended": true}),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{paused}");
    done.push((
        Action::ScheduleSuspensionSaved,
        paused["revision"].as_u64().ok_or("revision")?,
    ));

    let (status, cleared) = call(
        h,
        history,
        "DELETE",
        uri,
        &format!("\"{}\"", paused["revision"]),
        &json!({}),
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{cleared}");
    done.push((
        Action::ScheduleDeleted,
        cleared["revision"].as_u64().ok_or("revision")?,
    ));
    Ok(done)
}

fn events_of(records: &[Record], tenant: Uuid) -> Result<Vec<Envelope>, serde_json::Error> {
    records
        .iter()
        .filter(|record| record.key == tenant.to_string())
        .map(Record::envelope)
        .collect()
}

fn assert_events(
    events: &[Envelope],
    tenant: Uuid,
    person: Uuid,
    impersonator: Option<&str>,
    target: &str,
    done: &[(Action, u64)],
) {
    let actions: Vec<_> = events.iter().map(|event| event.action).collect();
    let expected: Vec<_> = done.iter().map(|(action, _)| *action).collect();
    assert_eq!(
        actions, expected,
        "one event per successful write of {tenant}"
    );
    for (event, (action, revision)) in events.iter().zip(done) {
        assert_eq!(event.tenant_id.as_uuid(), tenant, "{action:?}");
        assert_eq!(event.service, "connectors");
        assert_eq!(event.category, Category::Admin);
        assert_eq!(event.outcome, Outcome::Success);
        assert_eq!(event.actor.id, person.to_string(), "{action:?}");
        assert_eq!(
            event.impersonator.as_ref().map(|i| i.person_id.as_str()),
            impersonator,
            "{action:?}"
        );
        assert_eq!(event.target.target_type, "connector_instance");
        assert_eq!(event.target.id, target);
        assert_eq!(event.request_id, "corr-audit");
        assert_eq!(event.details["revision"], *revision, "{action:?}");
    }
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL"]
async fn each_schedule_write_emits_one_event_in_the_caller_tenant_only() -> R {
    let Some(db) = connect_or_skip().await? else {
        return Ok(());
    };
    let (connector, uri) = identity();
    let history = Mock::new();
    let (audit, mut records) = insight_audit::Emitter::recording(crate::api::AUDIT_SERVICE);
    let view_as_a = audited_caller(TENANT_A, PERSON_A, Some("admin-x"))?;
    let own_b = audited_caller(TENANT_B, PERSON_B, None)?;
    let a = admin(&db, &history, TENANT_A, view_as_a, &connector, &audit).await?;
    let b = admin(&db, &history, TENANT_B, own_b, &connector, &audit).await?;

    let done_a = write_all(&a, &history, &uri).await?;
    let done_b = write_all(&b, &history, &uri).await?;

    let records = drain(&mut records);
    assert_eq!(records.len(), done_a.len() + done_b.len());
    let target = format!("{connector}/main");
    let events_a = events_of(&records, TENANT_A)?;
    let events_b = events_of(&records, TENANT_B)?;
    assert_events(
        &events_a,
        TENANT_A,
        PERSON_A,
        Some("admin-x"),
        &target,
        &done_a,
    );
    assert_events(&events_b, TENANT_B, PERSON_B, None, &target, &done_b);

    let saved = &events_a[0].details;
    assert_eq!(saved["crons"], json!(["0 3 * * *"]));
    let resources = &events_a[1].details["resources"];
    assert_eq!(resources["dbt_query_memory_bytes"], 5_368_709_120_u64);
    let paused = &events_a[2].details;
    assert_eq!(paused["suspended"], true);
    assert_eq!(paused["pending"], false);

    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        sea_orm::DatabaseBackend::MySql,
        "DELETE FROM connector_suspensions WHERE connector = ?",
        [connector.clone().into()],
    ))
    .await?;
    clear(&db, &connector).await
}
