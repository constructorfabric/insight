use insight_audit::{Action, Category, Envelope, Outcome};

use super::*;
use crate::test_support::{audited_caller, drain};

const TENANT_A: &str = "3a000000-0000-4000-8000-0000000000a1";
const TENANT_B: &str = "3b000000-0000-4000-8000-0000000000b2";
const CONFIGURED: [[&str; 3]; 2] = [["example", TENANT_A, "main"], ["example", TENANT_B, "main"]];
const PERSON_A: Uuid = Uuid::from_u128(0x3000_0000_0000_4000_8000_0000_0000_0a01);
const PERSON_B: Uuid = Uuid::from_u128(0x3000_0000_0000_4000_8000_0000_0000_0b02);

async fn call(
    app: &Router,
    ctx: SecurityContext,
    path: &str,
    body: Value,
) -> anyhow::Result<(StatusCode, Value)> {
    let response = app
        .clone()
        .oneshot(
            Request::post(path)
                .header("Authorization", "Bearer example")
                .header("Idempotency-Key", Uuid::now_v7().to_string())
                .header("Content-Type", "application/json")
                .header("x-request-id", "corr-sync")
                .extension(ctx)
                .body(Body::from(body.to_string()))?,
        )
        .await?;
    let status = response.status();
    let data = serde_json::from_slice(&to_bytes(response.into_body(), 16_384).await?)?;
    Ok((status, data))
}

async fn ended(db: &DatabaseConnection, runs: &Workflows, tenant: &str) -> anyhow::Result<Uuid> {
    let run = Uuid::now_v7();
    let name = format!("manual-sync-audit-{}", run.simple());
    let mut runs = runs.lock().await;
    let mut workflow = runs
        .values()
        .find(|workflow| workflow["metadata"]["labels"]["insight.cyberfabric.com/tenant"] == tenant)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("no workflow of tenant {tenant}"))?;
    workflow["metadata"]["name"] = json!(name);
    workflow["metadata"]["uid"] = json!(run);
    workflow["status"] = json!({"phase": "Failed", "finishedAt": CREATED});
    runs.insert(name.clone(), workflow);
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::MySql,
        "INSERT INTO ingestion_runs(sync_id,stand,insight_tenant_id,connector,source_id,workflow_name,started_at,execution)
         VALUES (?,'example',?,'example','main',?,'2026-01-15 12:00:00','2026-01-15 12:00:00')",
        [run.to_string().into(), Uuid::parse_str(tenant)?.into(), name.into()],
    ))
    .await?;
    Ok(run)
}

fn assert_event(
    event: &Envelope,
    action: Action,
    tenant: &str,
    person: Uuid,
    impersonator: Option<&str>,
    sync_id: &str,
) -> anyhow::Result<()> {
    assert_eq!(event.action, action);
    assert_eq!(event.tenant_id.as_uuid(), Uuid::parse_str(tenant)?);
    assert_eq!(event.service, "connectors");
    assert_eq!(event.category, Category::Admin);
    assert_eq!(event.outcome, Outcome::Success);
    assert_eq!(event.actor.id, person.to_string());
    assert_eq!(
        event.impersonator.as_ref().map(|i| i.person_id.as_str()),
        impersonator,
        "{action:?}"
    );
    assert_eq!(event.target.target_type, "connector_instance");
    assert_eq!(event.target.id, "example/main");
    assert_eq!(event.request_id, "corr-sync");
    assert_eq!(event.details["sync_id"], sync_id, "{action:?}");
    Ok(())
}

#[tokio::test]
#[ignore = "requires a dedicated INTEGRATION_TESTS_MARIADB_URL database"]
async fn each_sync_action_emits_one_event_in_the_caller_tenant_only() -> anyhow::Result<()> {
    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    crate::migration::Migrator::up(&db, None).await?;
    let runs = Workflows::default();
    let (cluster, url, server) = cluster_of(Arc::clone(&runs), &[TENANT_A, TENANT_B]).await?;
    let warehouse = Mock::new();
    let _cutover = crate::test_support::CUTOVER_LOCK.read().await;
    let ledger = crate::test_support::ledger_front(warehouse.url(), &CONFIGURED).await?;
    let (audit, mut records) = insight_audit::Emitter::recording(crate::api::AUDIT_SERVICE);
    let app = register_routes(
        Router::new(),
        &OpenApiRegistryImpl::new(),
        Arc::new(AppState {
            identity: IdentityClient::new(&url)?,
            ch: insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                &ledger, "example",
            )),
            schedule_slots: tokio::sync::Semaphore::new(2),
            status_slots: tokio::sync::Semaphore::new(4),
            schedule_db_timeout: crate::test_support::LIVE_DB_TIMEOUT,
            ingestion_read_slots: tokio::sync::Semaphore::new(2),
            cluster,
            db: db.clone(),
            audit,
        }),
        Arc::new(crate::domain::connector_catalog::load(false)?),
        None,
    );
    let view_as_a = audited_caller(Uuid::parse_str(TENANT_A)?, PERSON_A, Some("admin-x"))?;
    let own_b = audited_caller(Uuid::parse_str(TENANT_B)?, PERSON_B, None)?;
    let configured = || {
        warehouse.add(handlers::provide([Configured {
            connector: "example",
        }]));
    };

    configured();
    let started_a = call(&app, view_as_a.clone(), START, Value::Null).await?;
    assert_eq!(started_a.0, StatusCode::ACCEPTED, "{}", started_a.1);
    configured();
    let started_b = call(&app, own_b.clone(), START, Value::Null).await?;
    assert_eq!(started_b.0, StatusCode::ACCEPTED, "{}", started_b.1);
    configured();
    let refused = call(&app, view_as_a.clone(), START, Value::Null).await?;
    assert_eq!(refused.0, StatusCode::CONFLICT, "{}", refused.1);

    let run_a = ended(&db, &runs, TENANT_A).await?;
    let run_b = ended(&db, &runs, TENANT_B).await?;
    let started = json!({"execution_started_at": CREATED});
    let cancel = |run: Uuid| format!("{START}/{run}/cancel");
    let foreign = call(&app, own_b.clone(), &cancel(run_a), started.clone()).await?;
    assert_eq!(foreign.0, StatusCode::NOT_FOUND, "{}", foreign.1);
    let cancelled_a = call(&app, view_as_a, &cancel(run_a), started.clone()).await?;
    assert_eq!(cancelled_a.0, StatusCode::ACCEPTED, "{}", cancelled_a.1);
    let cancelled_b = call(&app, own_b, &cancel(run_b), started).await?;
    assert_eq!(cancelled_b.0, StatusCode::ACCEPTED, "{}", cancelled_b.1);

    let records = drain(&mut records);
    let keys: Vec<_> = records.iter().map(|record| record.key.as_str()).collect();
    assert_eq!(keys, [TENANT_A, TENANT_B, TENANT_A, TENANT_B]);
    let events = records
        .iter()
        .map(insight_audit::Record::envelope)
        .collect::<Result<Vec<_>, _>>()?;
    assert_event(
        &events[0],
        Action::SyncStarted,
        TENANT_A,
        PERSON_A,
        Some("admin-x"),
        RUN,
    )?;
    assert_event(
        &events[1],
        Action::SyncStarted,
        TENANT_B,
        PERSON_B,
        None,
        RUN,
    )?;
    assert_event(
        &events[2],
        Action::SyncCancelled,
        TENANT_A,
        PERSON_A,
        Some("admin-x"),
        &run_a.to_string(),
    )?;
    assert_event(
        &events[3],
        Action::SyncCancelled,
        TENANT_B,
        PERSON_B,
        None,
        &run_b.to_string(),
    )?;

    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::MySql,
        "DELETE FROM ingestion_runs WHERE sync_id IN (?, ?)",
        [run_a.to_string().into(), run_b.to_string().into()],
    ))
    .await?;
    server.abort();
    Ok(())
}
