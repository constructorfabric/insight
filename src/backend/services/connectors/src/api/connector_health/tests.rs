use std::collections::HashSet;

use toolkit_canonical_errors::{CanonicalError, Problem};

use super::*;
use crate::domain::connector_health::InstanceKey;
use crate::domain::connector_status::{Action, Condition, Connection, Decision, Status};

const NAMESPACE: &str = "gts.cf.insight.analytics_api.connector_health.v1~";

fn problem(error: CanonicalError) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::to_value(Problem::from(error))
}

#[test]
fn a_refusal_names_the_surface_it_refused() -> Result<(), Box<dyn std::error::Error>> {
    let p = problem(admin_only())?;
    assert_eq!(p["status"], 403);
    assert_eq!(p["context"]["resource_type"], NAMESPACE);
    Ok(())
}

#[test]
fn the_summary_contract_describes_the_recorded_schedule() -> Result<(), Box<dyn std::error::Error>>
{
    let document = serde_json::to_value(super::super::openapi_document()?)?;
    let schemas = &document["components"]["schemas"];

    assert_eq!(
        schemas["ConnectorHealth"]["properties"]["schedule"]["oneOf"][1]["$ref"],
        "#/components/schemas/AppliedSchedule"
    );
    assert_eq!(
        schemas["AppliedSchedule"]["properties"]["crons"]["minItems"],
        1
    );
    assert_eq!(
        schemas["AppliedSchedule"]["properties"]["suspended"]["type"],
        "boolean"
    );
    assert!(
        schemas["AppliedSchedule"]["required"]
            .as_array()
            .ok_or("required fields must be an array")?
            .contains(&serde_json::json!("suspended"))
    );
    assert_eq!(
        schemas["ScheduleOrigin"]["enum"],
        serde_json::json!(["api", "annotation", "descriptor", "default"])
    );
    Ok(())
}

#[test]
fn a_refusal_says_what_the_caller_is_missing() -> Result<(), Box<dyn std::error::Error>> {
    let p = problem(admin_only())?;
    assert_eq!(p["context"]["reason"], ADMIN_ONLY);
    Ok(())
}

#[test]
fn an_unusable_connector_name_is_a_bad_request_not_a_not_found()
-> Result<(), Box<dyn std::error::Error>> {
    let p = problem(unnamed_connector())?;
    assert_eq!(p["status"], 400);
    let violations = p["context"]["field_violations"]
        .as_array()
        .ok_or("field_violations must be an array")?;
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0]["field"], "connector");
    Ok(())
}

fn scope(source: Option<&str>) -> SyncScopeQuery {
    SyncScopeQuery {
        source_id: source.map(str::to_owned),
    }
}

#[test]
fn no_source_asks_about_every_installation_of_the_tenant() -> Result<(), Box<dyn std::error::Error>>
{
    assert!(parse_source(&scope(None))?.is_none());
    Ok(())
}

#[test]
fn a_source_narrows_to_one_installation() -> Result<(), Box<dyn std::error::Error>> {
    let source = parse_source(&scope(Some("claude-team-main")))?.ok_or("must narrow")?;
    assert_eq!(source.as_str(), "claude-team-main");
    Ok(())
}

#[test]
fn a_source_outside_the_vocabulary_is_a_bad_request() -> Result<(), Box<dyn std::error::Error>> {
    let refusal = parse_source(&scope(Some("Main")))
        .err()
        .ok_or("an unusable source must be refused")?;
    let p = problem(refusal)?;
    assert_eq!(p["status"], 400);
    assert_eq!(p["context"]["field_violations"][0]["field"], "source_id");
    Ok(())
}

#[test]
fn a_caller_without_a_tenant_is_refused() -> Result<(), Box<dyn std::error::Error>> {
    let ctx = toolkit_security::SecurityContext::builder()
        .subject_id(uuid::Uuid::from_u128(1))
        .subject_tenant_id(uuid::Uuid::nil())
        .build()?;
    let refusal = caller_tenant(&ctx)
        .err()
        .ok_or("a context without a tenant must be refused")?;
    assert_eq!(problem(refusal)?["status"], 403);
    Ok(())
}

#[test]
fn a_read_failure_does_not_repeat_the_warehouse_to_the_caller()
-> Result<(), Box<dyn std::error::Error>> {
    let leaky = insight_clickhouse::Error::Clickhouse(clickhouse::error::Error::BadResponse(
        "Code: 60. DB::Exception: Table ingestion_history.sync_events does not exist".to_owned(),
    ));
    let p = problem(read_error(leaky))?;
    assert_eq!(p["status"], 500);
    let body = serde_json::to_string(&p)?;
    assert!(
        !body.contains("ingestion_history"),
        "an internal relation name must not cross the wire: {body}"
    );
    assert!(!body.contains("DB::Exception"), "{body}");
    Ok(())
}

#[tokio::test]
async fn connector_summary_survives_a_history_read_error() {
    let db = sea_orm::MockDatabase::new(sea_orm::DbBackend::MySql)
        .append_query_errors([sea_orm::DbErr::Custom("fixture query error".into())])
        .into_connection();
    let mut response = ConnectorHealthResponse::from_facts(LedgerFacts::default(), Utc::now());
    response.connectors.push(row("example", None, true));
    let Some(tenant) = crate::domain::connector_schedules::Tenant::parse(TENANT) else {
        panic!("the test tenant is nil");
    };
    enrich_history(&db, "example", tenant, &mut response).await;
    assert_eq!(
        response.history_read_error.as_deref(),
        Some("The sync history cannot be read now.")
    );
    assert_eq!(response.connectors[0].connector, "example");
    assert!(response.connectors[0].configured);
    assert!(response.schedule_read_error.is_none());
}

const SYNCS_PATH: &str = "/v1/connector-health/example-connector/syncs?source_id=main";

const TENANT: uuid::Uuid = uuid::Uuid::from_u128(0x0004_438c);

async fn saved_history_api(
    runs: &[(Option<&str>, bool)],
    clickhouse_unavailable: bool,
) -> anyhow::Result<(axum::Router, Vec<String>, tokio::task::AbortHandle)> {
    use axum::{
        Router,
        http::StatusCode,
        routing::{get, post},
    };
    use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
    use sea_orm_migration::MigratorTrait;
    use serde_json::json;
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    let upstream = Router::new()
        .route("/v1/me", get(|| async {
            Json(json!({"roles": [{"role_id": "a4d11000-0000-4000-8000-000000000001"}]}))
        }))
        .route("/", post(move || async move {
            if clickhouse_unavailable {
                (StatusCode::SERVICE_UNAVAILABLE, "The fixture warehouse is unavailable.")
            } else {
                (StatusCode::NOT_FOUND, "Code: 60. DB::Exception: Table ingestion_history.sync_events does not exist. (UNKNOWN_TABLE)")
            }
        }));
    let upstream_task = tokio::spawn(async move { axum::serve(listener, upstream).await });

    let db = Database::connect(std::env::var("INTEGRATION_TESTS_MARIADB_URL")?).await?;
    crate::migration::Migrator::up(&db, None).await?;
    let mut cluster = crate::infra::cluster::Cluster::disabled();
    cluster.namespace = uuid::Uuid::new_v4().to_string();
    cluster.client = Some(kube::Client::try_from(kube::Config::new(url.parse()?))?);
    let epoch = chrono::DateTime::<Utc>::UNIX_EPOCH + chrono::Duration::days(1);
    let mut ids = Vec::new();
    for ((status, ready), minutes) in runs.iter().zip(0_i64..) {
        let id = uuid::Uuid::new_v4().to_string();
        let start = epoch + chrono::Duration::minutes(minutes);
        let end = start + chrono::Duration::seconds(30);
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::MySql,
            "INSERT INTO ingestion_runs (sync_id,stand,insight_tenant_id,connector,source_id,workflow_name,started_at,execution,finished_at,status,ready_at)
             VALUES (?,?,?,'example-connector','main','example-sync',?,?,?,?,?)",
            [id.clone().into(), cluster.namespace.clone().into(), TENANT.into(), start.into(), start.into(),
                status.map(|_|end).into(), (*status).into(), ready.then_some(end).into()],
        )).await?;
        ids.push(id);
    }

    let state = Arc::new(AppState {
        db,
        cluster,
        identity: insight_identity::IdentityClient::new(&url)?,
        ch: insight_clickhouse::Client::new(insight_clickhouse::Config::new(url, "default")),
        schedule_slots: tokio::sync::Semaphore::new(1),
        status_slots: tokio::sync::Semaphore::new(4),
        schedule_db_timeout: crate::domain::connector_schedules::DB_TIMEOUT,
        audit: insight_audit::Emitter::disabled("connectors"),
    });
    let router = Router::new()
        .route("/v1/connector-health", get(get_connector_health))
        .route(
            "/v1/connector-health/{connector}/syncs",
            get(get_connector_syncs),
        )
        .layer(Extension(
            toolkit_security::SecurityContext::builder()
                .subject_id(uuid::Uuid::from_u128(1))
                .subject_tenant_id(TENANT)
                .build()?,
        ))
        .layer(Extension(state));
    let router = crate::test_support::with_instance_status(router)?;
    Ok((router, ids, upstream_task.abort_handle()))
}

async fn get_json<T: serde::de::DeserializeOwned>(
    app: &axum::Router,
    path: &str,
) -> anyhow::Result<T> {
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    let response = app
        .clone()
        .oneshot(
            Request::get(path)
                .header("authorization", "Bearer example-token")
                .body(Body::empty())?,
        )
        .await?;
    assert_eq!(response.status(), StatusCode::OK, "GET {path}");
    Ok(serde_json::from_slice(
        &to_bytes(response.into_body(), 1 << 20).await?,
    )?)
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL"]
async fn summary_picks_the_latest_run_and_latest_ready_run_for_an_unconfigured_instance()
-> anyhow::Result<()> {
    let (app, ids, upstream) = saved_history_api(
        &[
            (Some("succeeded"), false),
            (None, true),
            (Some("failed"), false),
            (None, false),
        ],
        false,
    )
    .await?;
    let summary: serde_json::Value = get_json(&app, "/v1/connector-health").await?;
    upstream.abort();

    assert_eq!(summary["history_available"], true);
    assert_eq!(summary["connectors"].as_array().map(Vec::len), Some(1));
    let row = &summary["connectors"][0];
    assert_eq!(row["configured"], false);
    assert_eq!(row["latest_run"]["sync_id"], ids[3]);
    assert!(row["latest_run"]["finished_at"].is_null());
    assert_eq!(row["last_successful_run"]["sync_id"], ids[1]);
    assert_eq!(row["last_successful_run"]["status"], "succeeded");
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL"]
async fn summary_keeps_the_active_sync_when_a_later_run_is_queued() -> anyhow::Result<()> {
    let (app, ids, upstream) = saved_history_api(&[(None, false), (None, false)], false).await?;
    let summary: serde_json::Value = get_json(&app, "/v1/connector-health").await?;
    upstream.abort();
    assert_eq!(summary["connectors"][0]["latest_run"]["sync_id"], ids[0]);
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL"]
async fn syncs_returns_only_the_fifty_newest_runs() -> anyhow::Result<()> {
    let (app, ids, upstream) = saved_history_api(&[(Some("succeeded"), false); 52], false).await?;
    let history: SyncHistoryResponse = get_json(&app, SYNCS_PATH).await?;
    upstream.abort();

    assert_eq!(history.runs.len(), 50);
    let returned: Vec<_> = history.runs.iter().map(|run| &run.sync_id).collect();
    assert_eq!(returned, ids[2..].iter().rev().collect::<Vec<_>>());
    Ok(())
}

#[tokio::test]
#[ignore = "requires INTEGRATION_TESTS_MARIADB_URL"]
async fn clickhouse_outage_still_serves_stored_summary_and_syncs() -> anyhow::Result<()> {
    let (app, ids, upstream) = saved_history_api(&[(Some("failed"), false)], true).await?;
    let summary: serde_json::Value = get_json(&app, "/v1/connector-health").await?;
    assert!(summary["schedule_read_error"].is_string());
    assert_eq!(summary["connectors"][0]["latest_run"]["sync_id"], ids[0]);

    let history: SyncHistoryResponse = get_json(&app, SYNCS_PATH).await?;
    upstream.abort();

    assert!(history.syncs.is_empty());
    assert_eq!(
        history
            .runs
            .iter()
            .map(|run| &run.sync_id)
            .collect::<Vec<_>>(),
        [&ids[0]]
    );
    Ok(())
}

fn row(connector: &str, source_id: Option<&str>, configured: bool) -> ConnectorHealth {
    ConnectorHealth {
        configured,
        ..ConnectorHealth::unrecorded(
            connector.to_owned(),
            TENANT.to_string(),
            source_id.map(str::to_owned),
        )
    }
}

fn decision(connection: Connection, status: Status, actions: Vec<Action>) -> Decision {
    let condition = Condition {
        connection,
        pause: None,
    };
    Decision {
        condition,
        status,
        actions,
    }
}

fn working() -> Decision {
    decision(
        Connection::Confirmed,
        Status::Working,
        vec![Action::SyncNow, Action::Pause],
    )
}

fn listed(connector: &str, decision: Decision) -> InstanceStatus {
    InstanceStatus {
        connector: connector.to_owned(),
        source_id: "main".to_owned(),
        display_name: "Example".to_owned(),
        read_only: false,
        included_with: None,
        decision,
    }
}

fn attached(mut rows: Vec<ConnectorHealth>, listed: Vec<InstanceStatus>) -> Vec<ConnectorHealth> {
    let Some(tenant) = Tenant::parse(TENANT) else {
        panic!("the test tenant is nil");
    };
    attach_listed(&mut rows, tenant, listed);
    rows
}

#[test]
fn a_health_row_shows_the_decision_of_its_own_instance() {
    let failing = decision(
        Connection::Confirmed,
        Status::Failing {
            reason: "The last sync of Zoom Joined Meetings failed.".to_owned(),
        },
        vec![Action::SyncNow, Action::Pause],
    );

    let rows = attached(
        vec![
            row("zoom", Some("main"), true),
            row("zoom-joined", Some("main"), true),
            row("github", Some("main"), true),
            row("github", Some("other"), true),
            row("github", None, true),
        ],
        vec![
            listed("zoom", working()),
            listed("zoom-joined", failing.clone()),
            listed("github", working()),
        ],
    );

    let shown: Vec<Option<Decision>> = rows
        .into_iter()
        .map(|row| {
            Some(Decision {
                condition: row.condition?,
                status: row.status?,
                actions: row.actions?,
            })
        })
        .collect();
    assert_eq!(
        shown,
        [Some(working()), Some(failing), Some(working()), None, None]
    );
}

#[test]
fn a_connector_is_configured_exactly_when_the_instance_list_holds_it() {
    let checking = decision(Connection::Checking, Status::Checking, vec![]);

    let rows = attached(
        vec![
            row("github", Some("removed"), true),
            row("zoom", Some("main"), false),
        ],
        vec![listed("jira", checking), listed("zoom", working())],
    );

    let shown: Vec<(&str, Option<&str>, bool)> = rows
        .iter()
        .map(|row| {
            (
                row.connector.as_str(),
                row.source_id.as_deref(),
                row.configured,
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("github", Some("removed"), false),
            ("zoom", Some("main"), true),
            ("jira", Some("main"), true),
        ]
    );
    let added = &rows[2];
    assert!(added.condition.is_some() && added.last_sync.is_none() && added.latest_run.is_none());
}

#[test]
fn a_health_row_has_the_catalog_title_or_its_own_key() -> Result<(), Box<dyn std::error::Error>> {
    let catalog = crate::domain::connector_catalog::load(true)?;
    let mut rows =
        ["zoom", "zoom-joined", "not-in-the-catalog"].map(|name| row(name, Some("main"), true));

    attach_titles(&mut rows, &catalog);

    assert_eq!(
        rows.map(|row| row.title),
        ["Zoom", "Zoom Joined Meetings", "not-in-the-catalog"]
    );
    Ok(())
}

#[test]
fn a_removal_record_covers_only_its_own_instance_and_only_without_settings() {
    let removed = HashSet::from([InstanceKey {
        connector: "github".to_owned(),
        tenant_id: TENANT.to_string(),
        source_id: "main".to_owned(),
    }]);

    for (row, expected) in [
        (row("github", Some("main"), false), true),
        (row("github", Some("main"), true), false),
        (row("github", Some("other"), false), false),
        (row("github", None, false), false),
    ] {
        assert_eq!(row.is_removed(&removed), expected, "{row:?}");
    }
}
