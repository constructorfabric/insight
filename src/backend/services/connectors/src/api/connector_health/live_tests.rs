use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use axum::{Extension, Json, Router};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
};
use sea_orm_migration::MigratorTrait;
use serde_json::{Value, json};
use toolkit::api::OpenApiRegistryImpl;
use toolkit_security::SecurityContext;
use tower::ServiceExt;
use uuid::Uuid;

use crate::api::AppState;
use crate::infra::cluster_stub::{Scenario, Stub};
use crate::infra::identity::IdentityClient;

type R = Result<(), Box<dyn std::error::Error>>;

const TENANT: Uuid = Uuid::from_u128(0x0004_438a);
const OTHER_TENANT: Uuid = Uuid::from_u128(0x0004_438b);
const SOURCE: &str = "main";

const LEDGER_MIGRATION: &str = include_str!(
    "../../../../../../ingestion/scripts/migrations/20260827000000_connector-sync-history.sql"
);

struct Live {
    ch_url: String,
    ch_user: String,
    ch_password: String,
    db: DatabaseConnection,
}

async fn live_or_skip() -> Result<Option<Live>, Box<dyn std::error::Error>> {
    let ch_url = std::env::var("INTEGRATION_TESTS_CLICKHOUSE_URL").unwrap_or_default();
    let Ok(db_url) = std::env::var("INTEGRATION_TESTS_MARIADB_URL") else {
        eprintln!("skipping: INTEGRATION_TESTS_MARIADB_URL not set");
        return Ok(None);
    };
    if ch_url.is_empty() {
        eprintln!("skipping: INTEGRATION_TESTS_CLICKHOUSE_URL not set");
        return Ok(None);
    }
    let mut options = ConnectOptions::new(db_url);
    options.max_connections(4).sqlx_logging(false);
    let db = Database::connect(options).await?;
    crate::migration::Migrator::up(&db, None).await?;
    Ok(Some(Live {
        ch_url,
        ch_user: std::env::var("INTEGRATION_TESTS_CLICKHOUSE_USER").unwrap_or_default(),
        ch_password: std::env::var("INTEGRATION_TESTS_CLICKHOUSE_PASSWORD").unwrap_or_default(),
        db,
    }))
}

impl Live {
    fn ch(&self) -> insight_clickhouse::Client {
        let mut config = insight_clickhouse::Config::new(self.ch_url.as_str(), "default");
        if !self.ch_user.is_empty() {
            config = config.with_auth(self.ch_user.as_str(), self.ch_password.as_str());
        }
        insight_clickhouse::Client::new(config)
    }
}

async fn apply_ledger_migration(ch: &insight_clickhouse::Client) -> R {
    ch.system_query("CREATE DATABASE IF NOT EXISTS ingestion_history")
        .execute()
        .await?;
    let body: String = LEDGER_MIGRATION
        .lines()
        .filter(|line| !line.trim_start().starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n");
    for statement in body.split(';').filter(|s| !s.trim().is_empty()) {
        ch.system_query(statement).execute().await?;
    }
    Ok(())
}

async fn seed_ledger(ch: &insight_clickhouse::Client, connector: &str) -> R {
    let tick = format!("tick-{connector}");
    let rows = [
        format!("(now64(3), '{tick}', '', '', '', '', 'sweep.completed', '')"),
        format!(
            "(now64(3), '{tick}', '', '{connector}', '{TENANT}', '{SOURCE}', \
             'connector.configured', '')"
        ),
        format!(
            "(now64(3), '{tick}', '', '{connector}', '{OTHER_TENANT}', '{SOURCE}', \
             'connector.configured', '')"
        ),
        format!(
            "(now64(3), '{tick}', '101', '{connector}', '{TENANT}', '{SOURCE}', \
             'sync.completed', 'succeeded')"
        ),
        format!(
            "(now64(3), '{tick}', '202', '{connector}', '{OTHER_TENANT}', '{SOURCE}', \
             'sync.completed', 'failed')"
        ),
    ];
    ch.system_query(&format!(
        "INSERT INTO ingestion_history.sync_events \
         (ts, tick_id, job_id, connector, insight_tenant_id, source_id, event, status) VALUES {}",
        rows.join(", ")
    ))
    .execute()
    .await?;
    Ok(())
}

async fn seed_runs(db: &DatabaseConnection, stand: &str, connector: &str) -> R {
    let started = chrono::Utc::now() - chrono::Duration::minutes(5);
    for (sync_id, tenant) in [
        (run_of(TENANT, connector), TENANT),
        (run_of(OTHER_TENANT, connector), OTHER_TENANT),
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            "INSERT INTO ingestion_runs(sync_id,stand,insight_tenant_id,connector,source_id,workflow_name,\
             started_at,execution,finished_at,status) VALUES (?,?,?,?,?,'example',?,?,?,'succeeded')",
            vec![
                sync_id.into(),
                stand.into(),
                tenant.into(),
                connector.into(),
                SOURCE.into(),
                started.into(),
                started.into(),
                started.into(),
            ],
        ))
        .await?;
    }
    Ok(())
}

async fn seed_schedule_request(
    db: &DatabaseConnection,
    tenant: Uuid,
    connector: &str,
    revision: u64,
) -> R {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::MySql,
        "INSERT INTO connector_schedules (insight_tenant_id, connector, source_id, crons, \
         revision, updated_by, updated_at) VALUES (?,?,?,?,?,?,?)",
        vec![
            tenant.into(),
            connector.into(),
            SOURCE.into(),
            json!(["0 6 * * *"]).into(),
            revision.into(),
            Uuid::from_u128(1).into(),
            chrono::Utc::now().into(),
        ],
    ))
    .await?;
    Ok(())
}

fn run_of(tenant: Uuid, connector: &str) -> String {
    let marker = if tenant == TENANT { "a" } else { "b" };
    format!("{connector}-run-{marker}")
}

struct Harness {
    app: Router,
    identity: tokio::task::JoinHandle<()>,
    cluster: Stub,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.identity.abort();
    }
}

async fn harness(live: &Live, ctx: SecurityContext) -> Result<Harness, Box<dyn std::error::Error>> {
    let identity_app = Router::new().route(
        "/v1/me",
        axum::routing::get(|| async {
            Json(json!({"roles": [{"role_id": "a4d11000-0000-4000-8000-000000000001"}]}))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let identity = IdentityClient::new(&format!("http://{}", listener.local_addr()?))?;
    let identity_task = tokio::spawn(async move {
        let _ = axum::serve(listener, identity_app).await;
    });
    let cluster = Stub::start(Scenario::Missing, "example-tracker", SOURCE).await?;
    let state = Arc::new(AppState {
        db: live.db.clone(),
        ch: live.ch(),
        identity,
        cluster: cluster.cluster.clone(),
        schedule_slots: tokio::sync::Semaphore::new(4),
        status_slots: tokio::sync::Semaphore::new(4),
        schedule_db_timeout: crate::test_support::LIVE_DB_TIMEOUT,
        ingestion_read_slots: tokio::sync::Semaphore::new(4),
        audit: insight_audit::Emitter::disabled("connectors"),
    });
    let app = crate::test_support::with_instance_status(
        crate::api::build_operations(Router::new(), &OpenApiRegistryImpl::new())
            .layer(Extension(ctx))
            .layer(Extension(state)),
    )?;
    Ok(Harness {
        app,
        identity: identity_task,
        cluster,
    })
}

fn caller(tenant: Uuid) -> Result<SecurityContext, Box<dyn std::error::Error>> {
    Ok(SecurityContext::builder()
        .subject_id(Uuid::from_u128(1))
        .subject_tenant_id(tenant)
        .build()?)
}

async fn get(h: &Harness, uri: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let request = Request::builder()
        .uri(uri)
        .header("authorization", "Bearer synthetic-token")
        .body(Body::empty())?;
    let response = h.app.clone().oneshot(request).await?;
    let status = response.status();
    let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await?)?;
    if status != StatusCode::OK {
        return Err(format!("GET {uri} answered {status}: {body}").into());
    }
    Ok(body)
}

fn strings<'a>(items: &'a Value, field: &str) -> Vec<&'a str> {
    items
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item[field].as_str())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_CLICKHOUSE_URL and INTEGRATION_TESTS_MARIADB_URL"]
async fn an_admin_sees_the_ledger_and_runs_of_their_own_tenant_only() -> R {
    let Some(live) = live_or_skip().await? else {
        return Ok(());
    };
    let ch = live.ch();
    let _guard = crate::test_support::SYNC_EVENTS_LOCK.lock().await;
    apply_ledger_migration(&ch).await?;
    let connector = crate::test_support::connector_name();
    seed_ledger(&ch, &connector).await?;
    let h = harness(&live, caller(TENANT)?).await?;
    seed_runs(&live.db, &h.cluster.cluster.namespace, &connector).await?;
    let own = TENANT.to_string();

    let health = get(&h, "/v1/connector-health").await?;
    let rows: Vec<&Value> = health["connectors"]
        .as_array()
        .ok_or("connectors must be an array")?
        .iter()
        .filter(|row| row["connector"] == connector.as_str())
        .collect();
    let tenants: Vec<&str> = rows
        .iter()
        .filter_map(|row| row["tenant_id"].as_str())
        .collect();
    assert_eq!(
        tenants,
        [own.as_str()],
        "the summary should hold only the caller's instance of {connector}"
    );
    assert_eq!(
        rows[0]["latest_run"]["sync_id"],
        run_of(TENANT, &connector),
        "the summary should attach the caller's own run"
    );

    let unnamed = get(&h, &format!("/v1/connector-health/{connector}/syncs")).await?;
    assert_eq!(
        strings(&unnamed["syncs"], "job_id"),
        ["101"],
        "a window without a source should hold only the caller's syncs"
    );

    let foreign = get(
        &h,
        &format!(
            "/v1/connector-health/{connector}/syncs?tenant_id={OTHER_TENANT}&source_id={SOURCE}"
        ),
    )
    .await?;
    assert_eq!(
        strings(&foreign["syncs"], "job_id"),
        ["101"],
        "a tenant in the query string should not open another tenant's syncs"
    );
    assert_eq!(
        strings(&foreign["runs"], "sync_id"),
        [run_of(TENANT, &connector).as_str()],
        "a tenant in the query string should not open another tenant's runs"
    );
    assert_eq!(foreign["tenant_id"], own.as_str());
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_CLICKHOUSE_URL and INTEGRATION_TESTS_MARIADB_URL"]
async fn each_tenant_gets_sync_actions_and_only_its_own_saved_schedule_requests() -> R {
    let Some(live) = live_or_skip().await? else {
        return Ok(());
    };
    let ch = live.ch();
    let _guard = crate::test_support::SYNC_EVENTS_LOCK.lock().await;
    apply_ledger_migration(&ch).await?;
    let connector = crate::test_support::connector_name();
    seed_ledger(&ch, &connector).await?;
    let tenants = [(TENANT, 7_u64), (OTHER_TENANT, 9)];
    for (tenant, revision) in tenants {
        seed_schedule_request(&live.db, tenant, &connector, revision).await?;
    }

    for (tenant, saved_revision) in tenants {
        let h = harness(&live, caller(tenant)?).await?;
        let health = get(&h, "/v1/connector-health").await?;
        let row = health["connectors"]
            .as_array()
            .ok_or("connectors must be an array")?
            .iter()
            .find(|row| row["connector"] == connector.as_str())
            .ok_or("the summary must hold the caller's instance")?;
        assert_eq!(
            row["schedule_request"]["revision"], saved_revision,
            "the saved schedule request shown to tenant {tenant}: {row}"
        );
        assert_eq!(
            health["sync_actions_available"], true,
            "sync actions offered to tenant {tenant}"
        );
    }

    live.db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            "DELETE FROM connector_schedules WHERE connector = ?",
            [connector.into()],
        ))
        .await?;
    Ok(())
}
