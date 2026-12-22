use std::collections::BTreeMap;
use std::sync::Arc;

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, State},
    http::{Request, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use clickhouse::test::{Mock, handlers};
use sea_orm::{Database, DatabaseConnection};
use sea_orm_migration::MigratorTrait;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::Mutex};
use toolkit::api::OpenApiRegistryImpl;
use toolkit_security::SecurityContext;
use tower::ServiceExt;

use insight_identity::IdentityClient;

use super::*;
use crate::{api::register_routes, infra::cluster::Cluster};

const TENANT: &str = "10000000-0000-4000-8000-000000000001";
const RUN: &str = "20000000-0000-4000-8000-000000000001";
const CREATED: &str = "2026-01-15T12:00:00Z";
const START: &str = "/v1/connectors/example/main/syncs";
const KUBE: &str = "/apis/argoproj.io/v1alpha1/namespaces/example";

mod audit;

type Workflows = Arc<Mutex<BTreeMap<String, Value>>>;

#[derive(Debug, Serialize, clickhouse::Row)]
struct Configured {
    connector: &'static str,
}

async fn cluster(
    workflows: Workflows,
) -> anyhow::Result<(
    Cluster,
    String,
    tokio::task::JoinHandle<std::io::Result<()>>,
)> {
    cluster_of(workflows, &[TENANT]).await
}

fn parse_tenant(raw: &str) -> anyhow::Result<Tenant> {
    Tenant::parse(Uuid::parse_str(raw)?).ok_or_else(|| anyhow::anyhow!("nil tenant"))
}

fn cron(tenant: &str) -> anyhow::Result<(String, Value)> {
    cron_of("example", tenant)
}

fn cron_of(connector: &str, tenant: &str) -> anyhow::Result<(String, Value)> {
    let cron_name = Instance::parse(connector, "main")?.workflow_name(parse_tenant(tenant)?)?;
    let cron = json!({
        "apiVersion":"argoproj.io/v1alpha1",
        "kind":"CronWorkflow",
        "metadata":{
            "name":cron_name,"namespace":"example",
            "labels":{
                "insight.cyberfabric.com/connector":connector,
                "insight.cyberfabric.com/tenant":tenant,
                "app.kubernetes.io/component":"connector-sync"
            }
        },
        "spec":{"suspend":false,"workflowSpec":{
            "serviceAccountName":"example-reconcile",
            "workflowTemplateRef":{"name":"ingestion-pipeline"},
            "arguments":{"parameters":[
                {"name":"connection_name","value":format!("{connector}-main-{tenant}-conn")},
                {"name":"data_source","value":connector},
                {"name":"insight_source_id","value":"main"},
                {"name":"sync_dedup","value":"true"}
            ]}
        }}
    });
    Ok((cron_name, cron))
}

async fn cluster_of(
    workflows: Workflows,
    tenants: &[&str],
) -> anyhow::Result<(
    Cluster,
    String,
    tokio::task::JoinHandle<std::io::Result<()>>,
)> {
    let crons = tenants
        .iter()
        .map(|tenant| cron(tenant))
        .collect::<anyhow::Result<Vec<_>>>()?;
    cluster_with(workflows, crons).await
}

async fn cluster_with(
    workflows: Workflows,
    crons: Vec<(String, Value)>,
) -> anyhow::Result<(
    Cluster,
    String,
    tokio::task::JoinHandle<std::io::Result<()>>,
)> {
    let mut server = Router::new().route(
        "/v1/me",
        get(|| async {
            Json(json!({"roles":[{"role_id":"a4d11000-0000-4000-8000-000000000001"}]}))
        }),
    );
    let items: Vec<Value> = crons.iter().map(|(_, cron)| cron.clone()).collect();
    server = server.route(
        &format!("{KUBE}/cronworkflows"),
        get(move || async move {
            Json(json!({"apiVersion":"argoproj.io/v1alpha1","kind":"CronWorkflowList","metadata":{},"items":items}))
        }),
    );
    for (cron_name, cron) in crons {
        server = server.route(
            &format!("{KUBE}/cronworkflows/{cron_name}"),
            get(move || async { Json(cron) }),
        );
    }
    let server = server
        .route(&format!("{KUBE}/workflows"), get(list).post(create))
        .route(&format!("{KUBE}/workflows/{{name}}"), get(read).patch(mark))
        .with_state(workflows);
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    let task = tokio::spawn(async move { axum::serve(listener, server).await });
    let client = kube::Client::try_from(kube::Config::new(url.parse()?))?;
    Ok((Cluster::new(client, "example"), url, task))
}

async fn list(State(runs): State<Workflows>) -> Json<Value> {
    let items = runs.lock().await.values().cloned().collect::<Vec<_>>();
    Json(
        json!({"apiVersion":"argoproj.io/v1alpha1","kind":"WorkflowList","metadata":{},"items":items}),
    )
}

async fn create(State(runs): State<Workflows>, Json(mut body): Json<Value>) -> Response {
    let Some(name) = body["metadata"]["name"].as_str().map(str::to_owned) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    body["metadata"]["uid"] = json!(RUN);
    body["metadata"]["creationTimestamp"] = json!(CREATED);
    body["metadata"]["resourceVersion"] = json!("1");
    runs.lock().await.insert(name, body.clone());
    (StatusCode::CREATED, Json(body)).into_response()
}

async fn read(State(runs): State<Workflows>, Path(name): Path<String>) -> Response {
    if let Some(run) = runs.lock().await.get(&name) {
        return Json(run.clone()).into_response();
    }
    (StatusCode::NOT_FOUND, Json(json!({"apiVersion":"v1","kind":"Status","status":"Failure","reason":"NotFound","message":"missing workflow","code":404}))).into_response()
}

async fn mark(
    State(runs): State<Workflows>,
    Path(name): Path<String>,
    Json(body): Json<Value>,
) -> Response {
    let mut runs = runs.lock().await;
    let Some(run) = runs.get_mut(&name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    assert_eq!(body["metadata"]["uid"], RUN);
    assert_eq!(body["metadata"]["resourceVersion"], "1");
    run["spec"]["shutdown"] = body["spec"]["shutdown"].clone();
    run["metadata"]["annotations"] = body["metadata"]["annotations"].clone();
    Json(run.clone()).into_response()
}

async fn request(
    app: &Router,
    path: &str,
    id: Uuid,
    body: Value,
) -> anyhow::Result<(StatusCode, Value)> {
    request_as(app, TENANT, path, id, body).await
}

async fn request_as(
    app: &Router,
    tenant: &str,
    path: &str,
    id: Uuid,
    body: Value,
) -> anyhow::Result<(StatusCode, Value)> {
    let security = SecurityContext::builder()
        .subject_id(Uuid::from_u128(42))
        .subject_type("user")
        .subject_tenant_id(Uuid::parse_str(tenant)?)
        .build()
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let response = app
        .clone()
        .oneshot(
            Request::post(path)
                .header("Authorization", "Bearer example")
                .header("Idempotency-Key", id.to_string())
                .header("Content-Type", "application/json")
                .extension(security)
                .body(Body::from(body.to_string()))?,
        )
        .await?;
    let status = response.status();
    let data = serde_json::from_slice(&to_bytes(response.into_body(), 16_384).await?)?;
    Ok((status, data))
}

const ZOOM_JOINED: &str = "/v1/connectors/zoom-joined/main/syncs";

const RESUME_FIRST: &str = "Resume the schedule to start a sync.";

type SecretStore = Option<Arc<dyn crate::domain::connector_instances::store::ConnectorStore>>;

async fn app_of(
    db: DatabaseConnection,
    cluster: Cluster,
    url: &str,
    ledger: &str,
    store: SecretStore,
) -> anyhow::Result<Router> {
    crate::migration::Migrator::up(&db, None).await?;
    Ok(register_routes(
        Router::new(),
        &OpenApiRegistryImpl::new(),
        Arc::new(AppState {
            identity: IdentityClient::new(url)?,
            ch: insight_clickhouse::Client::new(insight_clickhouse::Config::new(ledger, "example")),
            schedule_slots: tokio::sync::Semaphore::new(2),
            status_slots: tokio::sync::Semaphore::new(4),
            schedule_db_timeout: crate::test_support::LIVE_DB_TIMEOUT,
            audit: insight_audit::Emitter::disabled("connectors"),
            cluster,
            db,
        }),
        Arc::new(crate::domain::connector_catalog::load(false)?),
        store,
    ))
}

async fn record(db: &DatabaseConnection, name: &str) -> anyhow::Result<()> {
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::MySql,
        "INSERT INTO ingestion_runs(sync_id,stand,insight_tenant_id,connector,source_id,workflow_name,started_at,execution)
         VALUES (?,'example',?,'example','main',?,'2026-01-15 12:00:00','2026-01-15 12:00:00')",
        [RUN.into(), Uuid::parse_str(TENANT)?.into(), name.into()],
    )).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires a dedicated INTEGRATION_TESTS_MARIADB_URL database"]
async fn one_confirmed_request_creates_one_workflow_and_cancels_only_its_execution()
-> anyhow::Result<()> {
    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    crate::migration::Migrator::up(&db, None).await?;
    let runs = Workflows::default();
    let (cluster, url, server) = cluster(Arc::clone(&runs)).await?;
    let warehouse = Mock::new();
    let _cutover = crate::test_support::CUTOVER_LOCK.read().await;
    let ledger =
        crate::test_support::ledger_front(warehouse.url(), &[["example", TENANT, "main"]]).await?;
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
            audit: insight_audit::Emitter::disabled("connectors"),
            cluster,
            db: db.clone(),
        }),
        Arc::new(crate::domain::connector_catalog::load(false)?),
        None,
    );
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::MySql,
        "INSERT INTO connector_suspensions(insight_tenant_id,connector,source_id,manual_paused) VALUES (?,'example','main',TRUE)",
        [Uuid::parse_str(TENANT)?.into()],
    ))
    .await?;
    warehouse.add(handlers::provide([Configured {
        connector: "example",
    }]));
    let paused = request(&app, START, Uuid::now_v7(), Value::Null).await?;
    assert_eq!(paused.0, StatusCode::CONFLICT);
    assert!(paused.1.to_string().contains(RESUME_FIRST), "{paused:?}");
    assert!(runs.lock().await.is_empty());
    db.execute_unprepared(
        "UPDATE connector_suspensions SET manual_paused=FALSE WHERE connector='example' AND source_id='main'",
    ).await?;

    let key = Uuid::now_v7();
    warehouse.add(handlers::provide([Configured {
        connector: "example",
    }]));
    let started = request(&app, START, key, Value::Null).await?;
    assert_eq!(started, (StatusCode::ACCEPTED, json!({"sync_id":RUN})));
    warehouse.add(handlers::provide([Configured {
        connector: "example",
    }]));
    assert_eq!(request(&app, START, key, Value::Null).await?, started);
    let neighbour = "20000000-0000-4000-8000-000000000002";
    warehouse.add(handlers::provide(Vec::<Configured>::new()));
    assert_eq!(
        request_as(&app, neighbour, START, key, Value::Null)
            .await?
            .0,
        StatusCode::NOT_FOUND
    );

    warehouse.add(handlers::provide([Configured {
        connector: "example",
    }]));
    let second = request(&app, START, Uuid::now_v7(), Value::Null).await?;
    assert_eq!(second.0, StatusCode::CONFLICT);
    assert_eq!(runs.lock().await.len(), 1);
    let name = format!("manual-sync-{}", key.simple());
    record(&db, &name).await?;
    let payload = json!({"execution_started_at":CREATED});
    let foreign = format!("/v1/connectors/example/other/syncs/{RUN}/cancel");
    assert_eq!(
        request(&app, &foreign, key, payload.clone()).await?.0,
        StatusCode::NOT_FOUND
    );
    let cancel = format!("{START}/{RUN}/cancel");
    assert_eq!(
        request_as(&app, neighbour, &cancel, key, payload.clone())
            .await?
            .0,
        StatusCode::NOT_FOUND
    );
    assert!(runs.lock().await[&name]["spec"]["shutdown"].is_null());
    let stale = json!({"execution_started_at":"2026-01-15T12:00:01Z"});
    assert_eq!(
        request(&app, &cancel, key, stale).await?.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        request(&app, &cancel, key, payload.clone()).await?.0,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        request(&app, &cancel, key, payload).await?.0,
        StatusCode::ACCEPTED
    );
    assert_eq!(runs.lock().await[&name]["spec"]["shutdown"], "Terminate");
    server.abort();
    Ok(())
}

#[tokio::test]
#[ignore = "requires a dedicated INTEGRATION_TESTS_MARIADB_URL database"]
async fn a_tenant_starts_and_cancels_only_its_own_syncs_on_an_install_of_another_tenant()
-> anyhow::Result<()> {
    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    crate::migration::Migrator::up(&db, None).await?;
    let neighbour = "20000000-0000-4000-8000-000000000002";
    let runs = Workflows::default();
    let (cluster, url, server) = cluster_of(Arc::clone(&runs), &[TENANT, neighbour]).await?;
    let warehouse = Mock::new();
    let _cutover = crate::test_support::CUTOVER_LOCK.read().await;
    let ledger = crate::test_support::ledger_front(
        warehouse.url(),
        &[["example", TENANT, "main"], ["example", neighbour, "main"]],
    )
    .await?;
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
            audit: insight_audit::Emitter::disabled("connectors"),
            cluster,
            db: db.clone(),
        }),
        Arc::new(crate::domain::connector_catalog::load(false)?),
        None,
    );

    warehouse.add(handlers::provide([Configured {
        connector: "example",
    }]));
    let key = Uuid::now_v7();
    let started = request_as(&app, neighbour, START, key, Value::Null).await?;
    assert_eq!(started, (StatusCode::ACCEPTED, json!({"sync_id":RUN})));
    let run = runs.lock().await[&format!("manual-sync-{}", key.simple())].clone();
    assert_eq!(
        run["metadata"]["labels"]["insight.cyberfabric.com/tenant"],
        neighbour
    );
    assert_eq!(
        run["metadata"]["labels"][INSTANCE_LABEL],
        Instance::parse("example", "main")?.workflow_name(parse_tenant(neighbour)?)?
    );
    let connection = run["spec"]["arguments"]["parameters"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("missing parameters"))?
        .iter()
        .find(|parameter| parameter["name"] == "connection_name")
        .map(|parameter| parameter["value"].clone());
    assert_eq!(
        connection,
        Some(json!(format!("example-main-{neighbour}-conn")))
    );

    let installed = Uuid::now_v7();
    let name = format!("manual-sync-installed-{}", installed.simple());
    runs.lock().await.insert(
        name.clone(),
        json!({"metadata":{"name":&name,"uid":installed.to_string()},"spec":{}}),
    );
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::MySql,
        "INSERT INTO ingestion_runs(sync_id,stand,insight_tenant_id,connector,source_id,workflow_name,started_at,execution)
         VALUES (?,'example',?,'example','main',?,'2026-01-15 12:00:00','2026-01-15 12:00:00')",
        [installed.to_string().into(), Uuid::parse_str(TENANT)?.into(), name.clone().into()],
    ))
    .await?;
    let cancel = format!("{START}/{installed}/cancel");
    let refused = request_as(
        &app,
        neighbour,
        &cancel,
        Uuid::now_v7(),
        json!({"execution_started_at":CREATED}),
    )
    .await?;
    assert_eq!(refused.0, StatusCode::NOT_FOUND, "{}", refused.1);
    assert!(runs.lock().await[&name]["spec"]["shutdown"].is_null());

    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::MySql,
        "DELETE FROM ingestion_runs WHERE sync_id = ?",
        [installed.to_string().into()],
    ))
    .await?;
    server.abort();
    Ok(())
}

#[tokio::test]
#[ignore = "requires a dedicated INTEGRATION_TESTS_MARIADB_URL database"]
async fn a_suspended_tenant_gets_paused_and_another_tenant_starts_its_sync() -> anyhow::Result<()> {
    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    crate::migration::Migrator::up(&db, None).await?;
    let neighbour = "20000000-0000-4000-8000-000000000002";
    let runs = Workflows::default();
    let (mut cluster, url, server) = cluster_of(Arc::clone(&runs), &[TENANT, neighbour]).await?;
    cluster.suspended_tenants = Arc::new([Uuid::parse_str(TENANT)?].into_iter().collect());
    let warehouse = Mock::new();
    let _cutover = crate::test_support::CUTOVER_LOCK.read().await;
    let ledger = crate::test_support::ledger_front(
        warehouse.url(),
        &[["example", TENANT, "main"], ["example", neighbour, "main"]],
    )
    .await?;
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
            audit: insight_audit::Emitter::disabled("connectors"),
            cluster,
            db: db.clone(),
        }),
        Arc::new(crate::domain::connector_catalog::load(false)?),
        None,
    );

    warehouse.add(handlers::provide([Configured {
        connector: "example",
    }]));
    let paused = request_as(&app, TENANT, START, Uuid::now_v7(), Value::Null).await?;
    assert_eq!(paused.0, StatusCode::CONFLICT, "{paused:?}");
    assert!(runs.lock().await.is_empty());

    warehouse.add(handlers::provide([Configured {
        connector: "example",
    }]));
    let key = Uuid::now_v7();
    let started = request_as(&app, neighbour, START, key, Value::Null).await?;
    assert_eq!(started.0, StatusCode::ACCEPTED, "{started:?}");
    let run = runs.lock().await[&format!("manual-sync-{}", key.simple())].clone();
    assert_eq!(
        run["metadata"]["labels"]["insight.cyberfabric.com/tenant"],
        neighbour
    );
    server.abort();
    Ok(())
}

#[tokio::test]
#[ignore = "requires a dedicated INTEGRATION_TESTS_MARIADB_URL database"]
async fn a_bundled_connector_syncs_now_while_its_main_instance_works() -> anyhow::Result<()> {
    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    let runs = Workflows::default();
    let (cluster, url, server) =
        cluster_with(Arc::clone(&runs), vec![cron_of("zoom-joined", TENANT)?]).await?;
    let warehouse = Mock::new();
    let _cutover = crate::test_support::CUTOVER_LOCK.read().await;
    let ledger =
        crate::test_support::ledger_front(warehouse.url(), &[["zoom", TENANT, "main"]]).await?;
    let app = app_of(db, cluster, &url, &ledger, None).await?;

    warehouse.add(handlers::provide([Configured {
        connector: "zoom-joined",
    }]));
    let started = request(&app, ZOOM_JOINED, Uuid::now_v7(), Value::Null).await?;

    assert_eq!(started.0, StatusCode::ACCEPTED, "{started:?}");
    assert_eq!(runs.lock().await.len(), 1);
    server.abort();
    Ok(())
}

#[tokio::test]
#[ignore = "requires a dedicated INTEGRATION_TESTS_MARIADB_URL database"]
async fn a_bundled_connector_cannot_sync_now_while_its_main_instance_checks() -> anyhow::Result<()>
{
    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    let runs = Workflows::default();
    let (cluster, url, server) =
        cluster_with(Arc::clone(&runs), vec![cron_of("zoom-joined", TENANT)?]).await?;
    let warehouse = Mock::new();
    let _cutover = crate::test_support::CUTOVER_LOCK.read().await;
    let ledger =
        crate::test_support::ledger_front(warehouse.url(), &[["zoom", TENANT, "main"]]).await?;
    let secrets = crate::infra::instance_stub::InstanceStub::start()
        .await
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    secrets
        .put_secret(json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": {
                "name": "insight-zoom-main",
                "labels": {
                    "app.kubernetes.io/part-of": "insight",
                    "insight.cyberfabric.com/tenant": TENANT
                },
                "annotations": {
                    "insight.cyberfabric.com/connector": "zoom",
                    "insight.cyberfabric.com/source-id": "main",
                    "insight.cyberfabric.com/updated-at": chrono::Utc::now().to_rfc3339()
                }
            },
            "data": {}
        }))
        .await;
    let app = app_of(db, cluster, &url, &ledger, Some(Arc::new(secrets.store()))).await?;

    warehouse.add(handlers::provide([Configured {
        connector: "zoom-joined",
    }]));
    let refused = request(&app, ZOOM_JOINED, Uuid::now_v7(), Value::Null).await?;

    assert_eq!(refused.0, StatusCode::CONFLICT, "{refused:?}");
    assert!(
        refused
            .1
            .to_string()
            .contains("Start a sync after the connection check passes."),
        "{refused:?}"
    );
    assert!(runs.lock().await.is_empty());
    server.abort();
    Ok(())
}

#[tokio::test]
#[ignore = "requires a dedicated INTEGRATION_TESTS_MARIADB_URL database"]
async fn a_sync_now_is_unavailable_while_the_status_cannot_be_read() -> anyhow::Result<()> {
    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    let tenant = "10000000-0000-4000-8000-00000000000c";
    let runs = Workflows::default();
    let (cluster, url, server) =
        cluster_with(Arc::clone(&runs), vec![cron_of("example", tenant)?]).await?;
    let warehouse = Mock::new();
    let _cutover = crate::test_support::CUTOVER_LOCK.read().await;
    let ledger =
        crate::test_support::ledger_front(warehouse.url(), &[["example", tenant, "main"]]).await?;
    let secrets_without_route = kube::Client::try_from(kube::Config::new(url.parse()?))?;
    let store =
        crate::infra::connector_secrets::KubernetesStore::new(secrets_without_route, "example");
    let app = app_of(db, cluster, &url, &ledger, Some(Arc::new(store))).await?;

    let refused = request_as(&app, tenant, START, Uuid::now_v7(), Value::Null).await?;

    assert_eq!(refused.0, StatusCode::SERVICE_UNAVAILABLE, "{refused:?}");
    assert!(runs.lock().await.is_empty());
    server.abort();
    Ok(())
}

#[tokio::test]
#[ignore = "requires a dedicated INTEGRATION_TESTS_MARIADB_URL database"]
async fn a_working_instance_whose_sync_cron_workflow_is_suspended_cannot_sync_now()
-> anyhow::Result<()> {
    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    let tenant = "10000000-0000-4000-8000-000000000009";
    let (cron_name, mut cron) = cron_of("example", tenant)?;
    cron["spec"]["suspend"] = json!(true);
    let runs = Workflows::default();
    let (cluster, url, server) = cluster_with(Arc::clone(&runs), vec![(cron_name, cron)]).await?;
    let warehouse = Mock::new();
    let _cutover = crate::test_support::CUTOVER_LOCK.read().await;
    let ledger =
        crate::test_support::ledger_front(warehouse.url(), &[["example", tenant, "main"]]).await?;
    let app = app_of(db, cluster, &url, &ledger, None).await?;

    warehouse.add(handlers::provide([Configured {
        connector: "example",
    }]));
    let refused = request_as(&app, tenant, START, Uuid::now_v7(), Value::Null).await?;

    assert_eq!(refused.0, StatusCode::CONFLICT, "{refused:?}");
    assert!(
        refused
            .1
            .to_string()
            .contains("Resume the schedule to start a sync."),
        "{refused:?}"
    );
    assert!(runs.lock().await.is_empty());
    server.abort();
    Ok(())
}

#[tokio::test]
#[ignore = "requires a dedicated INTEGRATION_TESTS_MARIADB_URL database"]
async fn a_bundled_connector_syncs_now_while_an_admin_paused_its_main_instance()
-> anyhow::Result<()> {
    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    let tenant = "10000000-0000-4000-8000-00000000000b";
    let runs = Workflows::default();
    let (cluster, url, server) =
        cluster_with(Arc::clone(&runs), vec![cron_of("zoom-joined", tenant)?]).await?;
    let warehouse = Mock::new();
    let _cutover = crate::test_support::CUTOVER_LOCK.read().await;
    let ledger =
        crate::test_support::ledger_front(warehouse.url(), &[["zoom", tenant, "main"]]).await?;
    let app = app_of(db.clone(), cluster, &url, &ledger, None).await?;
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::MySql,
        "INSERT INTO connector_suspensions(insight_tenant_id,connector,source_id,manual_paused) VALUES (?,'zoom','main',TRUE)",
        [Uuid::parse_str(tenant)?.into()],
    ))
    .await?;

    warehouse.add(handlers::provide([Configured {
        connector: "zoom-joined",
    }]));
    let started = request_as(&app, tenant, ZOOM_JOINED, Uuid::now_v7(), Value::Null).await?;

    assert_eq!(started.0, StatusCode::ACCEPTED, "{started:?}");
    server.abort();
    Ok(())
}

#[tokio::test]
#[ignore = "requires a dedicated INTEGRATION_TESTS_MARIADB_URL database"]
async fn an_admin_pause_saved_after_the_status_read_refuses_the_sync_now() -> anyhow::Result<()> {
    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    crate::migration::Migrator::up(&db, None).await?;
    let tenant = "10000000-0000-4000-8000-00000000000d";
    let runs = Workflows::default();
    let (cluster, _, server) =
        cluster_with(Arc::clone(&runs), vec![cron_of("example", tenant)?]).await?;
    let warehouse = Mock::new();
    warehouse.add(handlers::provide([Configured {
        connector: "example",
    }]));
    let state = AppState {
        db: db.clone(),
        ch: insight_clickhouse::Client::new(insight_clickhouse::Config::new(
            warehouse.url(),
            "example",
        )),
        identity: IdentityClient::new("")?,
        cluster,
        schedule_slots: tokio::sync::Semaphore::new(1),
        status_slots: tokio::sync::Semaphore::new(1),
        schedule_db_timeout: crate::test_support::LIVE_DB_TIMEOUT,
        audit: insight_audit::Emitter::disabled("connectors"),
    };
    let read_before_the_pause = Decision {
        status: Status::Working,
        actions: vec![Action::SyncNow, Action::Pause],
    };
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::MySql,
        "INSERT INTO connector_suspensions(insight_tenant_id,connector,source_id,manual_paused) VALUES (?,'example','main',TRUE)
         ON DUPLICATE KEY UPDATE manual_paused=TRUE",
        [Uuid::parse_str(tenant)?.into()],
    ))
    .await?;

    let result = start(
        &state,
        parse_tenant(tenant)?,
        &Instance::parse("example", "main")?,
        Uuid::now_v7(),
        Some(&read_before_the_pause),
    )
    .await;

    assert!(matches!(result, Err(Error::Paused)), "{result:?}");
    assert!(runs.lock().await.is_empty());
    server.abort();
    Ok(())
}
