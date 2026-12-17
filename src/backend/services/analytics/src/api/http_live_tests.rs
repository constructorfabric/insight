use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::response::Response;
use sea_orm::{ConnectOptions, Database, DatabaseConnection};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use toolkit::api::OpenApiRegistryImpl;
use toolkit_security::SecurityContext;

use crate::api::AppState;
use crate::config::GearConfig;
use crate::domain::metric_crud::{
    CustomMetric, WriteOutcome, create_custom_metric, fetch_custom_metric,
};
use crate::domain::metric_definitions::test_fixture::DrilldownFixture;
use crate::infra::identity::{ADMIN_ROLE_ID, IdentityClient};

const ENV_VAR: &str = "INTEGRATION_TESTS_MARIADB_URL";

type TestResult = Result<(), Box<dyn std::error::Error>>;

async fn connect_or_skip() -> Option<DatabaseConnection> {
    let Ok(url) = std::env::var(ENV_VAR) else {
        eprintln!("skipping: {ENV_VAR} not set");
        return None;
    };
    let mut opts = ConnectOptions::new(url);
    opts.max_connections(4).sqlx_logging(false);
    match Database::connect(opts).await {
        Ok(db) => Some(db),
        Err(e) => {
            eprintln!("skipping: cannot connect to {ENV_VAR}: {e}");
            None
        }
    }
}

fn dead_ch() -> insight_clickhouse::Client {
    insight_clickhouse::Client::new(insight_clickhouse::Config::new(
        "http://127.0.0.1:1",
        "analytics",
    ))
}

fn dead_anthropic() -> crate::infra::anthropic::AnthropicClient {
    #[expect(
        clippy::expect_used,
        reason = "a client with no proxy config cannot fail to build"
    )]
    crate::infra::anthropic::AnthropicClient::new(
        "http://127.0.0.1:1",
        std::time::Duration::from_secs(1),
    )
    .expect("client builds")
}

fn build_state_with_ch(
    db: DatabaseConnection,
    identity: IdentityClient,
    ch: insight_clickhouse::Client,
) -> AppState {
    AppState {
        db,
        ch,
        identity,
        anthropic: dead_anthropic(),
        ai_calls: Arc::new(tokio::sync::Semaphore::new(1)),
        report_generations: Arc::new(tokio::sync::Semaphore::new(1)),
        report_artifacts: Arc::new(tokio::sync::Semaphore::new(1)),
        drilldown_queries: Arc::new(tokio::sync::Semaphore::new(
            crate::api::MAX_CONCURRENT_QUERIES,
        )),
        drilldown_exports: Arc::new(tokio::sync::Semaphore::new(
            crate::api::MAX_CONCURRENT_EXPORTS,
        )),
        config: GearConfig::default(),
        external_links: insight_external_sources::ExternalSourceRegistry::default(),
        audit: insight_audit::Emitter::disabled("analytics"),
    }
}

fn live_ch_or_skip() -> Option<insight_clickhouse::Client> {
    let url = std::env::var("INTEGRATION_TESTS_CLICKHOUSE_URL").unwrap_or_default();
    if url.is_empty() {
        eprintln!("skipping: INTEGRATION_TESTS_CLICKHOUSE_URL not set");
        return None;
    }
    let mut config = insight_clickhouse::Config::new(url, "default");
    if let (Ok(user), Ok(password)) = (
        std::env::var("INTEGRATION_TESTS_CLICKHOUSE_USER"),
        std::env::var("INTEGRATION_TESTS_CLICKHOUSE_PASSWORD"),
    ) && !user.is_empty()
    {
        config = config.with_auth(user, password);
    }
    Some(insight_clickhouse::Client::new(config))
}

const TEST_PERSON: Uuid = Uuid::from_u128(0x018f_0000_0000_7000_8000_0000_0000_0001);
const VISIBLE_PERSON: Uuid = Uuid::from_u128(0x018f_0000_0000_7000_8000_0000_0000_0002);
const HIDDEN_PERSON: Uuid = Uuid::from_u128(0x018f_0000_0000_7000_8000_0000_0000_0003);

fn app(db: DatabaseConnection, tenant: Uuid) -> Router {
    let Ok(identity) = IdentityClient::new("http://127.0.0.1:1") else {
        unreachable!("the static identity url builds a client")
    };
    app_with_identity(db, tenant, identity)
}

fn app_with_identity(db: DatabaseConnection, tenant: Uuid, identity: IdentityClient) -> Router {
    app_with_identity_and_ch(db, tenant, identity, dead_ch())
}

fn app_with_identity_and_ch(
    db: DatabaseConnection,
    tenant: Uuid,
    identity: IdentityClient,
    ch: insight_clickhouse::Client,
) -> Router {
    let openapi = OpenApiRegistryImpl::new();
    let state = Arc::new(build_state_with_ch(db, identity, ch));
    super::register_routes(Router::new(), &openapi, state)
        .layer(from_fn_with_state(tenant, inject_host_context))
}

async fn spawn_identity(visible: &[Uuid]) -> Result<IdentityClient, Box<dyn std::error::Error>> {
    spawn_identity_with_roles(visible, false).await
}

async fn spawn_identity_with_roles(
    visible: &[Uuid],
    admin: bool,
) -> Result<IdentityClient, Box<dyn std::error::Error>> {
    let visible = Arc::new(
        visible
            .iter()
            .copied()
            .collect::<std::collections::HashSet<Uuid>>(),
    );

    let roles = if admin {
        json!([{"role_id": ADMIN_ROLE_ID.to_string()}])
    } else {
        json!([])
    };
    let app = Router::new()
        .route(
            "/v1/visible-persons",
            axum::routing::post(move |axum::Json(req): axum::Json<Value>| {
                let visible = Arc::clone(&visible);
                async move {
                    let granted = req["person_ids"]
                        .as_array()
                        .map(|ids| {
                            ids.iter()
                                .filter_map(|v| v.as_str())
                                .filter_map(|v| Uuid::parse_str(v).ok())
                                .filter(|person_id| visible.contains(person_id))
                                .map(|person_id| person_id.to_string())
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    axum::Json(json!({"visible": granted}))
                }
            }),
        )
        .route(
            "/v1/me",
            axum::routing::get(move || {
                let roles = roles.clone();
                async move { axum::Json(json!({"roles": roles})) }
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    Ok(IdentityClient::new(&format!("http://{addr}"))?)
}

fn metric_results_body(person_ids: &[Uuid]) -> Value {
    let ids = person_ids.iter().map(Uuid::to_string).collect::<Vec<_>>();
    json!({
        "entity": {"type": "person", "ids": ids},
        "period": {"from": "2026-01-01", "to": "2026-01-31"},
        "metrics": [{"metric_key": "ai.accepted_lines", "views": [{"view": "period"}]}],
    })
}

fn drilldown_body(person_id: Uuid) -> Value {
    json!({
        "metric_key": "git.commits",
        "entity": {"type": "person", "id": person_id.to_string()},
        "period": {"from": "2026-07-01", "to": "2026-07-28"},
        "limit": 100
    })
}

fn drilldown_export_body(person_id: Uuid) -> Value {
    json!({
        "metric_key": "git.commits",
        "entity": {"type": "person", "id": person_id.to_string()},
        "period": {"from": "2026-07-01", "to": "2026-07-28"},
        "filters": [],
        "display_dimensions": [],
        "format": "csv"
    })
}

async fn inject_host_context(
    axum::extract::State(tenant): axum::extract::State<Uuid>,
    mut req: Request<Body>,
    next: axum::middleware::Next,
) -> Response {
    let Ok(ctx) = SecurityContext::builder()
        .subject_id(TEST_PERSON)
        .subject_type("user")
        .subject_tenant_id(tenant)
        .build()
    else {
        unreachable!("subject_id + subject_tenant_id are set")
    };
    req.extensions_mut().insert(ctx);
    next.run(req).await
}

fn get(uri: &str) -> Result<Request<Body>, axum::http::Error> {
    Request::builder()
        .uri(uri)
        .header("authorization", "Bearer test-gateway-jwt")
        .body(Body::empty())
}

fn json_req(method: &str, uri: &str, body: &Value) -> Result<Request<Body>, axum::http::Error> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .header("authorization", "Bearer test-gateway-jwt")
        .body(Body::from(
            serde_json::to_vec(body).unwrap_or_else(|e| panic!("serialize body: {e}")),
        ))
}

async fn body_json(resp: Response) -> Result<Value, Box<dyn std::error::Error>> {
    let bytes = to_bytes(resp.into_body(), 256 * 1024).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn metric_results_forbids_a_person_outside_the_callers_visible_set() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity(&[VISIBLE_PERSON]).await?;
    let app = app_with_identity(db, Uuid::now_v7(), identity);

    let req = json_req(
        "POST",
        "/v1/metric-results",
        &metric_results_body(&[HIDDEN_PERSON]),
    )?;
    let resp = app.oneshot(req).await?;

    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "a person the caller cannot see must not resolve to data"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn metric_results_does_not_deny_a_person_inside_the_callers_visible_set() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity(&[VISIBLE_PERSON]).await?;
    let app = app_with_identity(db, Uuid::now_v7(), identity);

    let req = json_req(
        "POST",
        "/v1/metric-results",
        &metric_results_body(&[VISIBLE_PERSON]),
    )?;
    let resp = app.oneshot(req).await?;

    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "a visible person must pass the gate; the unreachable ClickHouse \
         answers inside the view, not as a request error"
    );
    let body = body_json(resp).await?;
    assert_eq!(
        body["metrics"][0]["views"][0]["view"], "error",
        "the admitted request must have reached ClickHouse and failed there"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn metric_drilldown_forbids_a_person_outside_the_callers_visible_set() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity(&[VISIBLE_PERSON]).await?;
    let app = app_with_identity(db, Uuid::now_v7(), identity);

    let req = json_req(
        "POST",
        "/v1/metric-drilldown",
        &drilldown_body(HIDDEN_PERSON),
    )?;
    let resp = app.oneshot(req).await?;

    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "a person the caller cannot see must not resolve to evidence rows"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn metric_drilldown_export_forbids_a_person_outside_the_callers_visible_set() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity(&[VISIBLE_PERSON]).await?;
    let app = app_with_identity(db, Uuid::now_v7(), identity);

    let req = json_req(
        "POST",
        "/v1/metric-drilldown/export",
        &drilldown_export_body(HIDDEN_PERSON),
    )?;
    let resp = app.oneshot(req).await?;

    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "the export route serves the same per-person evidence as the page route \
         and must deny the same callers"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn metric_results_answers_200_with_generic_error_views_when_clickhouse_is_down() -> TestResult
{
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let fixture = DrilldownFixture::insert(&db, &["git.commits"], &["repository"]).await?;
    let identity = spawn_identity(&[VISIBLE_PERSON]).await?;
    let result: anyhow::Result<()> = async {
        let app = app_with_identity(db.clone(), fixture.tenant_id, identity);
        let views = json!([
            {"view": "period"},
            {"view": "peer"},
            {"view": "timeseries", "bucket": "day"},
            {"view": "breakdown", "dimensions": ["repository"]},
            {"view": "rollup", "dimensions": ["repository"],
             "group_limit": {"count": 3, "include_remainder": true}}
        ]);
        let resp = app
            .oneshot(json_req(
                "POST",
                "/v1/metric-results",
                &json!({
                    "entity": {"type": "person", "ids": [VISIBLE_PERSON.to_string()]},
                    "period": {"from": "2026-07-01", "to": "2026-07-28"},
                    "metrics": [{
                        "metric_key": "git.commits",
                        "views": views
                    }]
                }),
            )?)
            .await?;
        anyhow::ensure!(
            resp.status() == StatusCode::OK,
            "a ClickHouse outage must not 500 the request, got {}",
            resp.status()
        );

        let body = body_json(resp).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        let metric = &body["metrics"][0];
        anyhow::ensure!(metric["metric_key"] == "git.commits");
        anyhow::ensure!(
            metric["drilldown"].is_object(),
            "drilldown capabilities still load alongside the failed views"
        );
        let views = metric["views"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("views must be an array"))?;
        anyhow::ensure!(views.len() == 5, "every requested view keeps its slot");
        for view in views {
            anyhow::ensure!(view["view"] == "error", "each failed view answers in place");
            anyhow::ensure!(view["code"] == "QUERY_FAILED");
            let message = view["message"].as_str().unwrap_or_default();
            anyhow::ensure!(
                !message.contains("127.0.0.1") && !message.contains("error sending request"),
                "a non-admin must not see transport detail, got: {message}"
            );
        }
        Ok(())
    }
    .await;
    fixture.delete(&db).await?;
    result.map_err(Into::into)
}

async fn create_identity_relations(ch: &insight_clickhouse::Client) -> anyhow::Result<()> {
    ch.system_query("CREATE DATABASE IF NOT EXISTS identity")
        .execute()
        .await?;
    ch.system_query(
        "CREATE TABLE IF NOT EXISTS identity.person_map (insight_tenant_id String, email String, person_id UUID) \
         ENGINE = MergeTree ORDER BY (insight_tenant_id, email)",
    )
    .execute()
    .await?;
    ch.system_query(
        "CREATE TABLE IF NOT EXISTS identity.account_assignment \
         (insight_tenant_id String, source_type String, insight_source_id UUID, account_id String, \
          person_id UUID, created_at DateTime64(6)) \
         ENGINE = MergeTree ORDER BY (insight_tenant_id, source_type, insight_source_id, account_id)",
    )
    .execute()
    .await?;
    Ok(())
}

async fn map_email(
    ch: &insight_clickhouse::Client,
    tenant_id: Uuid,
    email: &str,
    person_id: Uuid,
) -> anyhow::Result<()> {
    ch.system_query("INSERT INTO identity.person_map SELECT ?, ?, toUUID(?)")
        .bind(tenant_id.to_string())
        .bind(email)
        .bind(person_id.to_string())
        .execute()
        .await?;
    Ok(())
}

/// Binds an account the way the identity journal does: the source instance is
/// keyed by the hash of the connector's raw `insight_source_id`.
async fn bind_account(
    ch: &insight_clickhouse::Client,
    tenant_id: Uuid,
    account: &ObservedAccount<'_>,
    person_id: Uuid,
) -> anyhow::Result<()> {
    ch.system_query(
        "INSERT INTO identity.account_assignment \
         SELECT ?, ?, toUUID(UUIDNumToString(sipHash128(?))), ?, toUUID(?), now64(6)",
    )
    .bind(tenant_id.to_string())
    .bind(account.source_type)
    .bind(account.source_id)
    .bind(account.account_id)
    .bind(person_id.to_string())
    .execute()
    .await?;
    Ok(())
}

#[derive(Debug)]
struct ObservedAccount<'a> {
    source_type: &'a str,
    source_id: &'a str,
    account_id: &'a str,
}

/// The serving contract this build reads: `entity_id` is the SOURCE identity
/// and the runtime resolves it through the identity relations while it serves.
async fn create_observation_relation(
    ch: &insight_clickhouse::Client,
    relation: &str,
) -> anyhow::Result<()> {
    ch.system_query("CREATE DATABASE IF NOT EXISTS insight")
        .execute()
        .await?;
    ch.system_query(&format!(
        "CREATE TABLE {relation} (insight_tenant_id UUID, source_key String, entity_type String, \
         entity_id String, account_source_type String, account_source_id String, \
         account_id String, metric_date Date, measure_key String, observed_at DateTime64(3), \
         value Float64, subject_key Nullable(String), \
         dimensions Array(Tuple(key String, value String, label Nullable(String)))) \
         ENGINE = MergeTree ORDER BY (insight_tenant_id, metric_date)"
    ))
    .execute()
    .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB + ClickHouse (INTEGRATION_TESTS_MARIADB_URL / _CLICKHOUSE_URL)"]
async fn metric_results_mixes_data_and_not_ready_views_in_one_response() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let Some(ch) = live_ch_or_skip() else {
        return Ok(());
    };
    let fixture = DrilldownFixture::insert(&db, &["git.commits"], &[]).await?;
    let suffix = fixture.tenant_id.simple().to_string();
    let relation = format!("insight.test_{suffix}_metric_observations");
    create_observation_relation(&ch, &relation).await?;
    let person_email = format!("person-{suffix}@example.test");
    ch.system_query(&format!(
        "INSERT INTO {relation} SELECT '{tenant}', 'test_{suffix}', 'person', '{person_email}', \
         '', '', '', \
         toDate('2026-07-05') + number, 'value_count', now64(3), toFloat64(number + 1), NULL, [] \
         FROM numbers(3)",
        tenant = fixture.tenant_id,
    ))
    .execute()
    .await?;
    create_identity_relations(&ch).await?;
    map_email(&ch, fixture.tenant_id, &person_email, VISIBLE_PERSON).await?;

    let identity = spawn_identity(&[VISIBLE_PERSON]).await?;
    let result: anyhow::Result<()> = async {
        let app = app_with_identity_and_ch(db.clone(), fixture.tenant_id, identity, ch.clone());
        let resp = app
            .oneshot(json_req(
                "POST",
                "/v1/metric-results",
                &json!({
                    "entity": {"type": "person", "ids": [VISIBLE_PERSON.to_string()]},
                    "period": {"from": "2026-07-01", "to": "2026-07-28"},
                    "metrics": [{
                        "metric_key": "git.commits",
                        "views": [
                            {"view": "period"},
                            {"view": "timeseries", "bucket": "day"},
                            {"view": "peer"}
                        ]
                    }]
                }),
            )?)
            .await?;
        anyhow::ensure!(resp.status() == StatusCode::OK, "got {}", resp.status());

        let body = body_json(resp).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        let views = &body["metrics"][0]["views"];
        anyhow::ensure!(
            views[0]["view"] == "period",
            "the period view must answer with data, got {}",
            views[0]
        );
        anyhow::ensure!(
            views[0]["values"][0]["value"] == 6.0,
            "the period value must sum the seeded observations, got {}",
            views[0]["values"][0]
        );
        anyhow::ensure!(
            views[1]["view"] == "timeseries",
            "the timeseries view must answer with data, got {}",
            views[1]
        );
        anyhow::ensure!(
            views[2]["view"] == "not_ready" && views[2]["reason"] == "SOURCE_RELATION_MISSING",
            "the peer view must read not-ready alone on its missing cohort relation, got {}",
            views[2]
        );
        Ok(())
    }
    .await;
    let _ = ch
        .system_query(&format!("DROP TABLE IF EXISTS {relation}"))
        .execute()
        .await;
    fixture.delete(&db).await?;
    result.map_err(Into::into)
}

/// The `field` of the row a view answers for `person`, null when it has none.
fn entity_field(rows: &Value, person: Uuid, field: &str) -> Value {
    rows.as_array()
        .into_iter()
        .flatten()
        .find(|row| row["entity_id"] == person.to_string())
        .map_or(Value::Null, |row| row[field].clone())
}

#[tokio::test]
#[ignore = "requires live MariaDB + ClickHouse (INTEGRATION_TESTS_MARIADB_URL / _CLICKHOUSE_URL)"]
async fn another_tenants_identity_never_claims_this_tenants_observations() -> TestResult {
    // Both tenants know the same address and the same account, each as its own
    // person, and each holds observations under them. Only the reading tenant's
    // person may receive the reading tenant's observations.
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let Some(ch) = live_ch_or_skip() else {
        return Ok(());
    };
    let fixture = DrilldownFixture::insert(&db, &["git.commits"], &[]).await?;
    let suffix = fixture.tenant_id.simple().to_string();
    let relation = format!("insight.test_{suffix}_metric_observations");
    create_observation_relation(&ch, &relation).await?;

    let shared_email = format!("shared-{suffix}@example.test");
    let account_source = format!("source-{suffix}");
    let account_id = format!("account-{suffix}");
    let account = ObservedAccount {
        source_type: "github",
        source_id: &account_source,
        account_id: &account_id,
    };
    let other_tenant = Uuid::now_v7();
    let other_tenants_person = Uuid::now_v7();
    ch.system_query(&format!(
        "INSERT INTO {relation} VALUES \
         ('{tenant}', 'test_{suffix}', 'person', '{shared_email}', '', '', '', \
          toDate('2026-07-05'), 'value_count', now64(3), 1, NULL, []), \
         ('{tenant}', 'test_{suffix}', 'person', 'unmapped-{suffix}@example.test', \
          'github', '{account_source}', '{account_id}', \
          toDate('2026-07-06'), 'value_count', now64(3), 10, NULL, []), \
         ('{other_tenant}', 'test_{suffix}', 'person', '{shared_email}', '', '', '', \
          toDate('2026-07-05'), 'value_count', now64(3), 100, NULL, []), \
         ('{other_tenant}', 'test_{suffix}', 'person', 'unmapped-{suffix}@example.test', \
          'github', '{account_source}', '{account_id}', \
          toDate('2026-07-07'), 'value_count', now64(3), 1000, NULL, [])",
        tenant = fixture.tenant_id,
    ))
    .execute()
    .await?;

    create_identity_relations(&ch).await?;
    for (tenant, person) in [
        (fixture.tenant_id, VISIBLE_PERSON),
        (other_tenant, other_tenants_person),
    ] {
        map_email(&ch, tenant, &shared_email, person).await?;
        bind_account(&ch, tenant, &account, person).await?;
    }

    let identity = spawn_identity(&[VISIBLE_PERSON, other_tenants_person]).await?;
    let result: anyhow::Result<()> = async {
        let app = app_with_identity_and_ch(db.clone(), fixture.tenant_id, identity, ch.clone());
        let resp = app
            .oneshot(json_req(
                "POST",
                "/v1/metric-results",
                &json!({
                    "entity": {
                        "type": "person",
                        "ids": [VISIBLE_PERSON.to_string(), other_tenants_person.to_string()]
                    },
                    "period": {"from": "2026-07-01", "to": "2026-07-28"},
                    "metrics": [{
                        "metric_key": "git.commits",
                        "views": [{"view": "period"}, {"view": "timeseries", "bucket": "day"}]
                    }]
                }),
            )?)
            .await?;
        anyhow::ensure!(resp.status() == StatusCode::OK, "got {}", resp.status());

        let body = body_json(resp).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        let view = &body["metrics"][0]["views"][0];
        anyhow::ensure!(view["view"] == "period", "got {view}");
        let value_of = |person: Uuid| entity_field(&view["values"], person, "value");
        anyhow::ensure!(
            value_of(VISIBLE_PERSON) == json!(11.0),
            "the reading tenant's person keeps both the e-mail and the account row, got {view}"
        );
        anyhow::ensure!(
            value_of(other_tenants_person).is_null(),
            "the other tenant's person must claim nothing here, got {view}"
        );

        let series = &body["metrics"][0]["views"][1];
        anyhow::ensure!(series["view"] == "timeseries", "got {series}");
        let total_of = |person: Uuid| entity_field(&series["series"], person, "total");
        anyhow::ensure!(
            total_of(VISIBLE_PERSON) == json!(11.0),
            "the reading tenant's series keeps both rows, got {series}"
        );
        anyhow::ensure!(
            total_of(other_tenants_person).is_null(),
            "the other tenant's person must have no series here, got {series}"
        );
        Ok(())
    }
    .await;
    let _ = ch
        .system_query(&format!("DROP TABLE IF EXISTS {relation}"))
        .execute()
        .await;
    fixture.delete(&db).await?;
    result.map_err(Into::into)
}

/// The evidence contract a drilldown reads: keyed by the source identity, like
/// the observations, and resolved through the identity relations while served.
async fn create_evidence_relation(
    ch: &insight_clickhouse::Client,
    relation: &str,
) -> anyhow::Result<()> {
    ch.system_query("CREATE DATABASE IF NOT EXISTS insight")
        .execute()
        .await?;
    ch.system_query(&format!(
        "CREATE TABLE {relation} (insight_tenant_id String, source_key String, entity_type String, \
         entity_id String, account_source_type String, account_source_id String, \
         account_id String, metric_date Date, observed_at Nullable(DateTime64(3)), \
         measure_key String, record_id String, record_kind String, granularity String, \
         record_label String, contribution Nullable(Float64), subject_key Nullable(String), \
         dimensions Array(Tuple(key String, value String, label Nullable(String))), \
         details Map(String, String)) \
         ENGINE = MergeTree ORDER BY (insight_tenant_id, metric_date)"
    ))
    .execute()
    .await?;
    Ok(())
}

/// The identity journal a drilldown pins its cursor to and names a roster from.
async fn create_identity_journal(ch: &insight_clickhouse::Client) -> anyhow::Result<()> {
    ch.system_query("CREATE DATABASE IF NOT EXISTS identity")
        .execute()
        .await?;
    ch.system_query(
        "CREATE TABLE IF NOT EXISTS identity.identity_inputs \
         (unique_key String, insight_tenant_id UUID, insight_source_id UUID, \
          insight_source_type String, source_account_id Nullable(String), value_type String, \
          value Nullable(String), value_field_name String, operation_type String, \
          _synced_at DateTime64(3), _version Int64) \
         ENGINE = ReplacingMergeTree(_version) ORDER BY unique_key",
    )
    .execute()
    .await?;
    ch.system_query(
        "CREATE TABLE IF NOT EXISTS identity.identity_persons \
         (id UInt64, value_type String, insight_source_type String, insight_source_id UUID, \
          insight_tenant_id UUID, value_id Nullable(String), value_full_text Nullable(String), \
          value Nullable(String), value_effective Nullable(String), person_id UUID, \
          author_person_id UUID, reason Nullable(String), created_at DateTime64(6, 'UTC'), \
          _synced_at DateTime64(3, 'UTC')) \
         ENGINE = MergeTree ORDER BY id",
    )
    .execute()
    .await?;
    Ok(())
}

async fn name_person(
    ch: &insight_clickhouse::Client,
    tenant_id: Uuid,
    person_id: Uuid,
    display_name: &str,
) -> anyhow::Result<()> {
    ch.system_query(
        "INSERT INTO identity.identity_persons \
         (id, value_type, insight_source_type, insight_source_id, insight_tenant_id, \
          value_effective, person_id, author_person_id, created_at, _synced_at) \
         SELECT sipHash64(?), 'display_name', 'test', toUUID(?), toUUID(?), ?, toUUID(?), \
                toUUID(?), now64(6), now64(3)",
    )
    .bind(person_id.to_string())
    .bind(Uuid::now_v7().to_string())
    .bind(tenant_id.to_string())
    .bind(display_name)
    .bind(person_id.to_string())
    .bind(person_id.to_string())
    .execute()
    .await?;
    Ok(())
}

/// One drilldown page over July, as `(status, body)` — a failed read has no
/// rows to report, so the body is only decoded on success.
async fn drilldown_page(app: &Router, entity: &Value) -> anyhow::Result<(StatusCode, Value)> {
    let body = json!({
        "metric_key": "git.commits",
        "entity": entity,
        "period": {"from": "2026-07-01", "to": "2026-07-28"},
        "limit": 100
    });
    let resp = app
        .clone()
        .oneshot(json_req("POST", "/v1/metric-drilldown", &body)?)
        .await?;
    let status = resp.status();
    if status != StatusCode::OK {
        return Ok((status, Value::Null));
    }
    let page = body_json(resp).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok((status, page))
}

fn sorted_dates(page: &Value) -> Vec<Value> {
    let mut dates = page_column(page, "date");
    dates.sort_by_key(ToString::to_string);
    dates
}

/// The CSV export of the same July selection, as `(status, body)`.
async fn drilldown_csv(app: &Router, entity: &Value) -> anyhow::Result<(StatusCode, String)> {
    let body = json!({
        "metric_key": "git.commits",
        "entity": entity,
        "period": {"from": "2026-07-01", "to": "2026-07-28"},
        "filters": [],
        "display_dimensions": [],
        "format": "csv"
    });
    let resp = app
        .clone()
        .oneshot(json_req("POST", "/v1/metric-drilldown/export", &body)?)
        .await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 256 * 1024).await?;
    Ok((status, String::from_utf8(bytes.to_vec())?))
}

/// The `column` of every row on a page, in the order served.
fn page_column(page: &Value, column: &str) -> Vec<Value> {
    page["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| row["values"][column].clone())
        .collect()
}

/// Evidence both tenants hold under the shared address and account: the
/// reading tenant's by e-mail (07-05) and by account (07-06), the other's on
/// 07-07.
async fn insert_shared_identity_evidence(
    ch: &insight_clickhouse::Client,
    relation: &str,
    tenant: Uuid,
    other_tenant: Uuid,
    account: &ObservedAccount<'_>,
) -> anyhow::Result<()> {
    let suffix = tenant.simple().to_string();
    let shared_email = format!("shared-{suffix}@example.test");
    let (account_source, account_id) = (account.source_id, account.account_id);
    ch.system_query(&format!(
        "INSERT INTO {relation} VALUES \
         ('{tenant}', 'test_{suffix}', 'person', '{shared_email}', '', '', '', \
          '2026-07-05', NULL, 'value_count', 'by-email', 'commit', 'event', '', 1, NULL, [], map()), \
         ('{tenant}', 'test_{suffix}', 'person', 'unmapped-{suffix}@example.test', \
          'github', '{account_source}', '{account_id}', \
          '2026-07-06', NULL, 'value_count', 'by-account', 'commit', 'event', '', 10, NULL, [], map()), \
         ('{other_tenant}', 'test_{suffix}', 'person', '{shared_email}', \
          'github', '{account_source}', '{account_id}', \
          '2026-07-07', NULL, 'value_count', 'other-tenant', 'commit', 'event', '', 100, NULL, [], map())"
    ))
    .execute()
    .await?;

    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB + ClickHouse (INTEGRATION_TESTS_MARIADB_URL / _CLICKHOUSE_URL)"]
async fn another_tenants_identity_never_claims_this_tenants_drilldown_evidence() -> TestResult {
    // Both tenants know the same address and the same account, each as its own
    // person, and each holds evidence under them. A drilldown lists only the
    // reading tenant's records, and only for the reading tenant's person.
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let Some(ch) = live_ch_or_skip() else {
        return Ok(());
    };
    let fixture = DrilldownFixture::insert(&db, &["git.commits"], &[]).await?;
    let suffix = fixture.tenant_id.simple().to_string();
    let relation = format!("insight.test_{suffix}_metric_evidence");
    create_evidence_relation(&ch, &relation).await?;

    let other_tenant = Uuid::now_v7();
    let other_tenants_person = Uuid::now_v7();
    let shared_email = format!("shared-{suffix}@example.test");
    let account_source = format!("source-{suffix}");
    let account_id = format!("account-{suffix}");
    let account = ObservedAccount {
        source_type: "github",
        source_id: &account_source,
        account_id: &account_id,
    };
    insert_shared_identity_evidence(&ch, &relation, fixture.tenant_id, other_tenant, &account)
        .await?;

    create_identity_relations(&ch).await?;
    create_identity_journal(&ch).await?;
    for (tenant, person, name) in [
        (fixture.tenant_id, VISIBLE_PERSON, "Example Reader"),
        (other_tenant, other_tenants_person, "Example Other"),
    ] {
        map_email(&ch, tenant, &shared_email, person).await?;
        bind_account(&ch, tenant, &account, person).await?;
        name_person(&ch, tenant, person, name).await?;
    }

    let identity = spawn_identity(&[VISIBLE_PERSON, other_tenants_person]).await?;
    let result: anyhow::Result<()> = async {
        let app = app_with_identity_and_ch(db.clone(), fixture.tenant_id, identity, ch.clone());
        let own_dates = [json!("2026-07-05"), json!("2026-07-06")];

        let (status, page) = drilldown_page(
            &app,
            &json!({"type": "person", "id": VISIBLE_PERSON.to_string()}),
        )
        .await?;
        anyhow::ensure!(status == StatusCode::OK, "own person: got {status}");
        anyhow::ensure!(
            sorted_dates(&page) == own_dates,
            "the reading tenant's person keeps both its e-mail and its account record, got {page}"
        );

        let (status, page) = drilldown_page(
            &app,
            &json!({"type": "person", "id": other_tenants_person.to_string()}),
        )
        .await?;
        anyhow::ensure!(status == StatusCode::OK, "other person: got {status}");
        anyhow::ensure!(
            sorted_dates(&page).is_empty(),
            "the other tenant's person must claim nothing here, got {page}"
        );

        let roster = json!({
            "type": "persons",
            "ids": [VISIBLE_PERSON.to_string(), other_tenants_person.to_string()]
        });
        let (status, page) = drilldown_page(&app, &roster).await?;
        anyhow::ensure!(status == StatusCode::OK, "roster: got {status}");
        anyhow::ensure!(
            sorted_dates(&page) == own_dates,
            "a roster lists only the reading tenant's records, got {page}"
        );
        anyhow::ensure!(
            page_column(&page, "person")
                .iter()
                .all(|who| who == "Example Reader"),
            "every record belongs to the reading tenant's person, got {page}"
        );

        let (status, csv) = drilldown_csv(&app, &roster).await?;
        anyhow::ensure!(status == StatusCode::OK, "export: got {status}");
        anyhow::ensure!(
            csv.contains("2026-07-05") && csv.contains("2026-07-06"),
            "the export carries the reading tenant's records, got {csv}"
        );
        anyhow::ensure!(
            !csv.contains("2026-07-07") && !csv.contains("Example Other"),
            "the export must carry nothing of the other tenant, got {csv}"
        );
        Ok(())
    }
    .await;
    let _ = ch
        .system_query(&format!("DROP TABLE IF EXISTS {relation}"))
        .execute()
        .await;
    fixture.delete(&db).await?;
    result.map_err(Into::into)
}

#[tokio::test]
#[ignore = "requires live ClickHouse (INTEGRATION_TESTS_CLICKHOUSE_URL)"]
async fn a_person_is_named_only_from_the_reading_tenants_identity_rows() -> TestResult {
    // Both tenants name the same person id, each its own way, and the neighbour
    // also names a person this tenant does not know.
    let Some(ch) = live_ch_or_skip() else {
        return Ok(());
    };
    create_identity_journal(&ch).await?;
    let tenant = Uuid::now_v7();
    let other_tenant = Uuid::now_v7();
    let shared_person = Uuid::now_v7();
    let neighbours_person = Uuid::now_v7();
    name_person(&ch, tenant, shared_person, "Example Reader").await?;
    name_person(&ch, other_tenant, shared_person, "Example Other").await?;
    name_person(&ch, other_tenant, neighbours_person, "Example Neighbour").await?;

    let asked = [shared_person, neighbours_person];
    let display_names =
        |names: &std::collections::HashMap<Uuid, super::person_names::PersonName>| {
            let mut found: Vec<(Uuid, String)> = names
                .iter()
                .map(|(person, name)| (*person, name.display_name.clone()))
                .collect();
            found.sort();
            found
        };

    let ctx = crate::domain::metric_results::test_ctx(tenant);
    let ours = super::person_names::lookup_or_empty(&ch, &ctx, &asked).await;
    let theirs = super::person_names::lookup_or_empty(
        &ch,
        &crate::domain::metric_results::test_ctx(other_tenant),
        &asked,
    )
    .await;
    assert_eq!(
        display_names(&ours),
        [(shared_person, "Example Reader".to_owned())],
        "the reading tenant names only its own person, under its own name"
    );
    assert_eq!(
        display_names(&theirs),
        {
            let mut expected = vec![
                (shared_person, "Example Other".to_owned()),
                (neighbours_person, "Example Neighbour".to_owned()),
            ];
            expected.sort();
            expected
        },
        "the neighbour keeps its own names"
    );

    let relation: Vec<String> = ch
        .scoped(&ctx)?
        .query(&format!(
            "SELECT display_name FROM {} WHERE person_id IN ? ORDER BY display_name",
            super::person_names::named_persons()
        ))?
        .bind(tenant.to_string())
        .bind(&asked[..])
        .fetch_all::<String>()
        .await?;
    assert_eq!(
        relation,
        ["Example Reader"],
        "the shared relation of names holds the reading tenant's rows alone"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB + ClickHouse (INTEGRATION_TESTS_MARIADB_URL / _CLICKHOUSE_URL)"]
async fn a_drilldown_over_an_unbuilt_relation_answers_an_empty_page_and_a_file() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let Some(ch) = live_ch_or_skip() else {
        return Ok(());
    };
    let fixture = DrilldownFixture::insert(&db, &["git.commits"], &[]).await?;
    let identity = spawn_identity(&[VISIBLE_PERSON]).await?;
    let result: anyhow::Result<()> = async {
        let app = app_with_identity_and_ch(db.clone(), fixture.tenant_id, identity, ch.clone());

        let resp = app
            .clone()
            .oneshot(json_req(
                "POST",
                "/v1/metric-drilldown",
                &drilldown_body(VISIBLE_PERSON),
            )?)
            .await?;
        anyhow::ensure!(resp.status() == StatusCode::OK, "got {}", resp.status());

        let body = body_json(resp).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        anyhow::ensure!(
            body["not_ready"] == "SOURCE_RELATION_MISSING",
            "the page must say why it is empty, got {body}"
        );
        anyhow::ensure!(
            body["rows"].as_array().is_some_and(Vec::is_empty),
            "a not-ready page carries no rows, got {}",
            body["rows"]
        );
        anyhow::ensure!(
            body["next_cursor"].is_null(),
            "there is no next page of nothing, got {}",
            body["next_cursor"]
        );
        anyhow::ensure!(
            body["columns"]
                .as_array()
                .is_some_and(|columns| !columns.is_empty()),
            "the columns come off the plan, not off rows, got {}",
            body["columns"]
        );

        let resp = app
            .oneshot(json_req(
                "POST",
                "/v1/metric-drilldown/export",
                &drilldown_export_body(VISIBLE_PERSON),
            )?)
            .await?;
        anyhow::ensure!(
            resp.status() == StatusCode::OK,
            "the export must download, got {}",
            resp.status()
        );
        let disposition = resp
            .headers()
            .get("content-disposition")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        anyhow::ensure!(
            disposition.contains(".csv"),
            "the file keeps the name it would have had, got {disposition}"
        );
        let csv = String::from_utf8(to_bytes(resp.into_body(), 1 << 20).await?.to_vec())?;
        let lines: Vec<&str> = csv.lines().filter(|line| !line.is_empty()).collect();
        anyhow::ensure!(
            lines.len() == 1,
            "a header and no records is the whole file, got {lines:?}"
        );
        Ok(())
    }
    .await;
    fixture.delete(&db).await?;
    result.map_err(Into::into)
}

#[tokio::test]
#[ignore = "requires live MariaDB + ClickHouse (INTEGRATION_TESTS_MARIADB_URL / _CLICKHOUSE_URL)"]
async fn a_drilldown_over_a_built_relation_pages_the_records_behind_the_measure() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let Some(ch) = live_ch_or_skip() else {
        return Ok(());
    };
    let fixture = DrilldownFixture::insert(&db, &["git.commits"], &[]).await?;
    let suffix = fixture.tenant_id.simple().to_string();
    let evidence = format!("insight.test_{suffix}_metric_evidence");
    let person_email = format!("person-{suffix}@example.test");
    ch.system_query("CREATE DATABASE IF NOT EXISTS insight")
        .execute()
        .await?;
    ch.system_query(&format!(
        "CREATE TABLE {evidence} (insight_tenant_id String, source_key String, entity_type String, \
         entity_id String, account_source_type String, account_source_id String, \
         account_id String, metric_date Date, observed_at Nullable(DateTime64(3)), \
         measure_key String, record_id String, record_kind String, granularity String, \
         record_label String, contribution Nullable(Float64), subject_key Nullable(String), \
         dimensions Array(Tuple(key String, value String, label Nullable(String))), \
         details Map(String, String)) \
         ENGINE = MergeTree ORDER BY (insight_tenant_id, source_key, entity_id, metric_date)"
    ))
    .execute()
    .await?;
    ch.system_query(&format!(
        "INSERT INTO {evidence} VALUES ('{tenant}', 'test_{suffix}', 'person', \
         '{person_email}', '', '', '', toDate('2026-07-05'), now64(3), 'value_count', \
         'rec-1', 'commit', 'event', 'first commit', 1.0, NULL, [], map())",
        tenant = fixture.tenant_id,
    ))
    .execute()
    .await?;
    create_identity_relations(&ch).await?;
    map_email(&ch, fixture.tenant_id, &person_email, VISIBLE_PERSON).await?;
    create_identity_journal(&ch).await?;

    let identity = spawn_identity(&[VISIBLE_PERSON]).await?;
    let result: anyhow::Result<()> = async {
        let app = app_with_identity_and_ch(db.clone(), fixture.tenant_id, identity, ch.clone());
        let resp = app
            .oneshot(json_req(
                "POST",
                "/v1/metric-drilldown",
                &drilldown_body(VISIBLE_PERSON),
            )?)
            .await?;
        anyhow::ensure!(resp.status() == StatusCode::OK, "got {}", resp.status());

        let body = body_json(resp).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        anyhow::ensure!(
            body["not_ready"].is_null(),
            "a relation that is there carries no marker, got {}",
            body["not_ready"]
        );
        anyhow::ensure!(
            body["rows"].as_array().map(Vec::len) == Some(1),
            "the seeded record must come back, got {}",
            body["rows"]
        );
        Ok(())
    }
    .await;
    let _ = ch
        .system_query(&format!("DROP TABLE IF EXISTS {evidence}"))
        .execute()
        .await;
    fixture.delete(&db).await?;
    result.map_err(Into::into)
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn admins_see_the_underlying_error_when_clickhouse_is_down() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let fixture = DrilldownFixture::insert(&db, &["git.commits"], &[]).await?;
    let identity = spawn_identity_with_roles(&[VISIBLE_PERSON], true).await?;
    let result: anyhow::Result<()> = async {
        let app = app_with_identity(db.clone(), fixture.tenant_id, identity);
        let resp = app
            .oneshot(json_req(
                "POST",
                "/v1/metric-results",
                &json!({
                    "entity": {"type": "person", "ids": [VISIBLE_PERSON.to_string()]},
                    "period": {"from": "2026-07-01", "to": "2026-07-28"},
                    "metrics": [{
                        "metric_key": "git.commits",
                        "views": [{"view": "period"}]
                    }]
                }),
            )?)
            .await?;
        anyhow::ensure!(resp.status() == StatusCode::OK);

        let body = body_json(resp).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        let view = &body["metrics"][0]["views"][0];
        anyhow::ensure!(view["view"] == "error");
        let message = view["message"].as_str().unwrap_or_default();
        anyhow::ensure!(
            !message.is_empty() && !message.contains("could not be computed"),
            "an admin must see the underlying description, got: {message}"
        );
        Ok(())
    }
    .await;
    fixture.delete(&db).await?;
    result.map_err(Into::into)
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn metric_drilldown_validates_selection_before_clickhouse_error() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let fixture = DrilldownFixture::insert(&db, &["git.commits"], &["repository"]).await?;
    let identity = spawn_identity(&[VISIBLE_PERSON]).await?;
    let result: anyhow::Result<()> = async {
        let app = app_with_identity(db.clone(), fixture.tenant_id, identity);
        let body = json!({
            "metric_key": "git.commits",
            "entity": {"type": "person", "id": VISIBLE_PERSON.to_string()},
            "period": {"from": "2026-07-01", "to": "2026-07-28"},
            "filters": [{"dimension": "repository", "values": ["org/repo"]}],
            "display_dimensions": ["repository"],
            "limit": 100
        });
        let resp = app
            .clone()
            .oneshot(json_req("POST", "/v1/metric-drilldown", &body)?)
            .await?;
        anyhow::ensure!(resp.status() == StatusCode::BAD_REQUEST);
        let resp = app
            .clone()
            .oneshot(json_req(
                "POST",
                "/v1/metric-drilldown/export",
                &drilldown_export_body(VISIBLE_PERSON),
            )?)
            .await?;
        anyhow::ensure!(resp.status() == StatusCode::BAD_REQUEST);
        let export = json!({
            "metric_key": "git.commits",
            "entity": {"type": "person", "id": "person@example.com"},
            "period": {"from": "2026-07-01", "to": "2026-07-28"},
            "filters": [],
            "display_dimensions": [],
            "format": "csv"
        });
        let resp = app
            .oneshot(json_req("POST", "/v1/metric-drilldown/export", &export)?)
            .await?;
        anyhow::ensure!(resp.status() == StatusCode::BAD_REQUEST);
        Ok(())
    }
    .await;
    fixture.delete(&db).await?;
    result.map_err(Into::into)
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn metric_drilldown_rejects_invalid_selection_without_clickhouse() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity(&[VISIBLE_PERSON]).await?;
    let app = app_with_identity(db, Uuid::now_v7(), identity);
    for body in [
        json!({
            "metric_key": "git.commits",
            "entity": {"type": "team", "id": "team"},
            "period": {"from": "2026-07-01", "to": "2026-07-28"},
            "limit": 100
        }),
        json!({
            "metric_key": "git.commits",
            "entity": {"type": "person", "id": ""},
            "period": {"from": "2026-07-01", "to": "2026-07-28"},
            "limit": 100
        }),
        json!({
            "metric_key": "git.commits",
            "entity": {"type": "person", "id": VISIBLE_PERSON.to_string()},
            "period": {"from": "2026-07-28", "to": "2026-07-01"},
            "limit": 100
        }),
        json!({
            "metric_key": "git.commits",
            "entity": {"type": "person", "id": "person@example.com"},
            "period": {"from": "2026-07-01", "to": "2026-07-28"},
            "limit": 100
        }),
        json!({
            "metric_key": "git.commits",
            "entity": {"type": "person", "id": "00000000-0000-0000-0000-000000000000"},
            "period": {"from": "2026-07-01", "to": "2026-07-28"},
            "limit": 100
        }),
    ] {
        let resp = app
            .clone()
            .oneshot(json_req("POST", "/v1/metric-drilldown", &body)?)
            .await?;
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "should reject: {body:?}"
        );
    }
    Ok(())
}

const SOME_OTHER_ROLE: Uuid = Uuid::from_u128(0x018f_0000_0000_7000_8000_0000_0000_0009);

async fn spawn_identity_me(roles: &[Uuid]) -> Result<IdentityClient, Box<dyn std::error::Error>> {
    let roles: Vec<Value> = roles
        .iter()
        .map(|role_id| json!({"role_id": role_id.to_string()}))
        .collect();
    let roles = Arc::new(roles);

    let app = Router::new().route(
        "/v1/me",
        axum::routing::get(move || {
            let roles = Arc::clone(&roles);
            async move { axum::Json(json!({"roles": *roles})) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(IdentityClient::new(&format!("http://{addr}"))?)
}

fn app_with_usage_collection_off(db: DatabaseConnection, tenant: Uuid) -> Router {
    let Ok(identity) = IdentityClient::new("http://127.0.0.1:1") else {
        unreachable!("the static identity url builds a client")
    };
    let mut config = GearConfig::default();
    config.usage.enabled = false;
    let openapi = OpenApiRegistryImpl::new();
    let state = Arc::new(AppState {
        db,
        ch: dead_ch(),
        identity,
        anthropic: dead_anthropic(),
        ai_calls: Arc::new(tokio::sync::Semaphore::new(1)),
        report_generations: Arc::new(tokio::sync::Semaphore::new(1)),
        report_artifacts: Arc::new(tokio::sync::Semaphore::new(1)),
        drilldown_queries: Arc::new(tokio::sync::Semaphore::new(
            crate::api::MAX_CONCURRENT_QUERIES,
        )),
        drilldown_exports: Arc::new(tokio::sync::Semaphore::new(
            crate::api::MAX_CONCURRENT_EXPORTS,
        )),
        config,
        external_links: insight_external_sources::ExternalSourceRegistry::default(),
        audit: insight_audit::Emitter::disabled("analytics"),
    });
    super::register_routes(Router::new(), &openapi, state)
        .layer(from_fn_with_state(tenant, inject_host_context))
}

fn beacon(path: &str) -> Value {
    json!({
        "meta": {},
        "records": [{
            "name": "page_view",
            "context_session_id": "s-1",
            "context_app_name": "insight-frontend",
            "context_app_version": "0.0.0",
            "data": {"path": path},
        }],
    })
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn usage_config_is_served_to_any_signed_in_caller() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let app = app(db, Uuid::now_v7());

    let resp = app.oneshot(get("/v1/usage/config")?).await?;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body_json(resp).await?["enabled"], json!(true));
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn usage_config_reports_an_instance_that_collects_nothing() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let app = app_with_usage_collection_off(db, Uuid::now_v7());

    let resp = app.oneshot(get("/v1/usage/config")?).await?;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        body_json(resp).await?["enabled"],
        json!(false),
        "the SPA decides whether to start the SDK from this alone"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn a_beacon_is_accepted_even_when_the_event_store_is_unreachable() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let app = app(db, Uuid::now_v7());

    let req = json_req("POST", "/v1/usage/events", &beacon("/portal/manage"))?;
    let resp = app.oneshot(req).await?;

    assert_eq!(
        resp.status(),
        StatusCode::NO_CONTENT,
        "a tracking failure must never reach the reader — ClickHouse is dead here"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn a_beacon_is_accepted_and_dropped_when_collection_is_off() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let app = app_with_usage_collection_off(db, Uuid::now_v7());

    let req = json_req("POST", "/v1/usage/events", &beacon("/portal/manage"))?;
    let resp = app.oneshot(req).await?;

    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn the_usage_summary_is_refused_without_the_admin_role() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity_me(&[SOME_OTHER_ROLE]).await?;
    let app = app_with_identity(db, Uuid::now_v7(), identity);

    let resp = app
        .oneshot(json_req("GET", "/v1/usage/summary", &json!({}))?)
        .await?;
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "holding some other role is not administrative authority"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn the_usage_summary_fails_closed_when_the_role_check_cannot_be_made() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let app = app(db, Uuid::now_v7());

    let resp = app
        .oneshot(json_req("GET", "/v1/usage/summary", &json!({}))?)
        .await?;
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn the_usage_summary_admits_an_admin_and_reaches_the_store() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity_me(&[ADMIN_ROLE_ID]).await?;
    let app = app_with_identity(db, Uuid::now_v7(), identity);

    let resp = app
        .oneshot(json_req("GET", "/v1/usage/summary", &json!({}))?)
        .await?;
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn a_malformed_day_is_refused_before_the_store_is_asked() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity_me(&[ADMIN_ROLE_ID]).await?;
    let app = app_with_identity(db, Uuid::now_v7(), identity);

    let req = json_req("GET", "/v1/usage/summary?since=not-a-date", &json!({}))?;
    let resp = app.oneshot(req).await?;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    Ok(())
}

const USAGE_LISTS: [&str; 3] = ["/v1/usage/people", "/v1/usage/pages", "/v1/usage/actions"];

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn every_usage_list_is_refused_without_the_admin_role() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity_me(&[SOME_OTHER_ROLE]).await?;

    for path in USAGE_LISTS {
        let app = app_with_identity(db.clone(), Uuid::now_v7(), identity.clone());

        let resp = app.oneshot(get(path)?).await?;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{path}");
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn every_usage_list_admits_an_admin_and_reaches_the_store() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity_me(&[ADMIN_ROLE_ID]).await?;

    for path in USAGE_LISTS {
        let app = app_with_identity(db.clone(), Uuid::now_v7(), identity.clone());

        let resp = app.oneshot(get(&format!("{path}?direction=asc"))?).await?;
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR, "{path}");
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn an_order_a_list_cannot_take_is_refused_before_the_store_is_asked() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity_me(&[ADMIN_ROLE_ID]).await?;

    for uri in [
        "/v1/usage/people?sort=views",
        "/v1/usage/pages?sort=last_seen",
        "/v1/usage/actions?direction=sideways",
        "/v1/feedback?direction=sideways",
    ] {
        let app = app_with_identity(db.clone(), Uuid::now_v7(), identity.clone());

        let resp = app.oneshot(get(uri)?).await?;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{uri}");
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn every_custom_metric_write_is_refused_without_the_admin_role() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let identity = spawn_identity_me(&[SOME_OTHER_ROLE]).await?;
    let metric = json!({
        "metric_key": "custom.admin_only",
        "label": "Admin only",
        "entity_type": "person",
        "format": "integer",
        "direction": "higher_is_better",
        "computation": "sum",
        "source_key": "custom_admin_only",
        "observation_sql": "SELECT 1",
        "measures": ["events"],
        "dimensions": [],
        "inputs": [{"role": "value", "measure_key": "events"}],
    });

    for (method, uri, body) in [
        ("POST", "/v1/metrics", metric.clone()),
        ("PUT", "/v1/metrics/custom.admin_only", metric.clone()),
        ("DELETE", "/v1/metrics/custom.admin_only", json!({})),
        (
            "POST",
            "/v1/metrics/import",
            json!({"metrics": [metric.clone()]}),
        ),
    ] {
        let app = app_with_identity(db.clone(), Uuid::now_v7(), identity.clone());

        let resp = app.oneshot(json_req(method, uri, &body)?).await?;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "{method} {uri}");
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB (INTEGRATION_TESTS_MARIADB_URL)"]
async fn only_an_admin_of_the_owning_tenant_deletes_a_custom_metric() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let (tenant, other_tenant) = (Uuid::now_v7(), Uuid::now_v7());
    let suffix = tenant.simple().to_string();
    let metric_key = format!("custom.d{suffix}");
    let metric: CustomMetric = serde_json::from_value(relabelling_custom_metric(
        &metric_key,
        &format!("custom_d{suffix}"),
        "SELECT 1",
    ))?;
    let outcome = create_custom_metric(&db, tenant, &metric).await?;
    assert!(matches!(outcome, WriteOutcome::Created), "seed the metric");

    let admin = spawn_identity_me(&[ADMIN_ROLE_ID]).await?;
    let non_admin = spawn_identity_me(&[SOME_OTHER_ROLE]).await?;
    let metric_path = format!("/v1/metrics/{metric_key}");
    let delete = || json_req("DELETE", &metric_path, &json!({}));

    for (caller, tenant_of_caller, identity, status) in [
        ("a non-admin", tenant, &non_admin, StatusCode::FORBIDDEN),
        (
            "an admin of another tenant",
            other_tenant,
            &admin,
            StatusCode::NOT_FOUND,
        ),
    ] {
        let app = app_with_identity(db.clone(), tenant_of_caller, identity.clone());
        let resp = app.oneshot(delete()?).await?;
        assert_eq!(resp.status(), status, "{caller}");
        let kept = fetch_custom_metric(&db, tenant, &metric_key).await?;
        assert!(kept.is_some(), "{caller} must not delete the metric");
    }

    let app = app_with_identity(db.clone(), tenant, admin);
    let resp = app.oneshot(delete()?).await?;
    assert_eq!(
        resp.status(),
        StatusCode::NO_CONTENT,
        "the owning admin deletes"
    );
    let gone = fetch_custom_metric(&db, tenant, &metric_key).await?;
    assert!(gone.is_none(), "the metric is gone after the delete");
    Ok(())
}

/// A custom metric over `table`, which holds both tenants' rows: the source
/// relabels every row it reads as `tenant`, so only the tenant binding keeps
/// the other tenant's rows out.
fn relabelling_custom_metric(metric_key: &str, source_key: &str, observation_sql: &str) -> Value {
    json!({
        "metric_key": metric_key,
        "label": "Two tenants",
        "entity_type": "person",
        "format": "integer",
        "direction": "higher_is_better",
        "computation": "sum",
        "source_key": source_key,
        "observation_sql": observation_sql,
        "measures": ["events"],
        "dimensions": [],
        "inputs": [{"role": "value", "measure_key": "events"}],
    })
}

fn relabelling_sql(tenant: Uuid, source_key: &str, from: &str) -> String {
    format!(
        "SELECT toUUID('{tenant}') AS insight_tenant_id, '{source_key}' AS source_key, \
         'person' AS entity_type, entity_id, metric_date, 'events' AS measure_key, \
         now64(3) AS observed_at, value, CAST(NULL AS Nullable(String)) AS subject_key, \
         CAST([] AS Array(Tuple(key String, value String, label Nullable(String)))) AS dimensions \
         FROM {from}"
    )
}

/// Both tenants' rows for the same person and day: the caller's value 1, the
/// other tenant's 100.
async fn create_two_tenant_table(
    ch: &insight_clickhouse::Client,
    table: &str,
    tenant: Uuid,
    other_tenant: Uuid,
) -> anyhow::Result<()> {
    ch.system_query(&format!(
        "CREATE TABLE {table} (insight_tenant_id UUID, entity_id String, metric_date Date, \
         value Float64) ENGINE = MergeTree ORDER BY insight_tenant_id"
    ))
    .execute()
    .await?;
    ch.system_query(&format!(
        "INSERT INTO {table} VALUES ('{tenant}', '{VISIBLE_PERSON}', '2026-07-05', 1), \
         ('{other_tenant}', '{VISIBLE_PERSON}', '2026-07-05', 100)"
    ))
    .execute()
    .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires live MariaDB + ClickHouse (INTEGRATION_TESTS_MARIADB_URL / _CLICKHOUSE_URL)"]
async fn a_tenants_custom_metric_answers_only_its_own_rows_and_stays_invisible_to_another_tenant()
-> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let Some(ch) = live_ch_or_skip() else {
        return Ok(());
    };
    let (tenant, other_tenant) = (Uuid::now_v7(), Uuid::now_v7());
    let suffix = tenant.simple().to_string();
    let table = format!("custom_two_tenant_{suffix}");
    let metric_key = format!("custom.k{suffix}");
    let source_key = format!("custom_s{suffix}");
    create_two_tenant_table(&ch, &table, tenant, other_tenant).await?;

    let identity = spawn_identity_with_roles(&[VISIBLE_PERSON], true).await?;
    let app = |tenant| app_with_identity_and_ch(db.clone(), tenant, identity.clone(), ch.clone());
    let metric_path = format!("/v1/metrics/{metric_key}");
    let result: anyhow::Result<()> = async {
        let created = app(tenant)
            .oneshot(json_req(
                "POST",
                "/v1/metrics",
                &relabelling_custom_metric(
                    &metric_key,
                    &source_key,
                    &relabelling_sql(tenant, &source_key, &table),
                ),
            )?)
            .await?;
        anyhow::ensure!(
            created.status() == StatusCode::CREATED,
            "an admin creates the custom metric, got {}",
            created.status()
        );

        let results_body = json!({
            "entity": {"type": "person", "ids": [VISIBLE_PERSON.to_string()]},
            "period": {"from": "2026-07-01", "to": "2026-07-28"},
            "metrics": [{
                "metric_key": metric_key,
                "views": [{"view": "period"}, {"view": "timeseries", "bucket": "day"}]
            }]
        });
        let resp = app(tenant)
            .oneshot(json_req("POST", "/v1/metric-results", &results_body)?)
            .await?;
        anyhow::ensure!(resp.status() == StatusCode::OK, "got {}", resp.status());
        let body = body_json(resp).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        let period = &body["metrics"][0]["views"][0];
        anyhow::ensure!(
            entity_field(&period["values"], VISIBLE_PERSON, "value") == json!(1.0),
            "the period must hold only the caller's row, got {period}"
        );
        let series = &body["metrics"][0]["views"][1];
        anyhow::ensure!(
            entity_field(&series["series"], VISIBLE_PERSON, "total") == json!(1.0),
            "the timeseries must hold only the caller's row, got {series}"
        );

        let listed = app(other_tenant).oneshot(get("/v1/metrics")?).await?;
        anyhow::ensure!(listed.status() == StatusCode::OK, "got {}", listed.status());
        let listed = body_json(listed)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        anyhow::ensure!(
            !listed.to_string().contains(&metric_key),
            "another tenant must not list the custom metric, got {listed}"
        );
        let fetched = app(other_tenant).oneshot(get(&metric_path)?).await?;
        anyhow::ensure!(
            fetched.status() == StatusCode::NOT_FOUND,
            "another tenant must not read the custom metric, got {}",
            fetched.status()
        );
        let queried = app(other_tenant)
            .oneshot(json_req("POST", "/v1/metric-results", &results_body)?)
            .await?;
        anyhow::ensure!(
            queried.status() != StatusCode::OK,
            "another tenant must not query the custom metric, got {}",
            queried.status()
        );
        Ok(())
    }
    .await;
    let _ = app(tenant)
        .oneshot(json_req("DELETE", &metric_path, &json!({}))?)
        .await;
    let _ = ch
        .system_query(&format!("DROP TABLE IF EXISTS {table}"))
        .execute()
        .await;
    result.map_err(Into::into)
}

#[tokio::test]
#[ignore = "requires live MariaDB + ClickHouse (INTEGRATION_TESTS_MARIADB_URL / _CLICKHOUSE_URL)"]
async fn custom_sql_that_would_escape_the_tenant_binding_is_refused_at_save() -> TestResult {
    let Some(db) = connect_or_skip().await else {
        return Ok(());
    };
    let Some(ch) = live_ch_or_skip() else {
        return Ok(());
    };
    let (tenant, other_tenant) = (Uuid::now_v7(), Uuid::now_v7());
    let suffix = tenant.simple().to_string();
    let table = format!("custom_two_tenant_{suffix}");
    let source_key = format!("custom_s{suffix}");
    create_two_tenant_table(&ch, &table, tenant, other_tenant).await?;

    let identity = spawn_identity_with_roles(&[VISIBLE_PERSON], true).await?;
    let source = |from: &str| relabelling_sql(tenant, &source_key, from);
    let refused = [
        (
            "an override of the binding",
            format!(
                "{} SETTINGS additional_table_filters = {{}}",
                source(&table)
            ),
        ),
        (
            "a nested override of the binding",
            source(&format!(
                "(SELECT * FROM {table} SETTINGS additional_table_filters = {{}})"
            )),
        ),
        ("a FORMAT clause", format!("{} FORMAT JSON", source(&table))),
        (
            "a dictionary read",
            source(&format!(
                "{table} WHERE dictHas('identity.people', tuple(entity_id))"
            )),
        ),
        (
            "a Join-table read",
            source(&format!(
                "{table} WHERE joinGet('identity.people', 'id', entity_id) != ''"
            )),
        ),
        (
            "IN over a table name",
            source(&format!(
                "{table} WHERE (insight_tenant_id, entity_id) IN {table}"
            )),
        ),
        (
            "the function form of IN",
            source(&format!(
                "{table} WHERE in((insight_tenant_id, entity_id), {table})"
            )),
        ),
        (
            "a table function",
            source(&format!("view(SELECT * FROM {table})")),
        ),
        (
            "a table without a tenant column",
            source(
                "(SELECT '' AS entity_id, today() AS metric_date, 1.0 AS value FROM system.one)",
            ),
        ),
    ];

    for (shape, sql) in refused {
        let metric_key = format!("custom.k{}", Uuid::now_v7().simple());
        let app = app_with_identity_and_ch(db.clone(), tenant, identity.clone(), ch.clone());
        let resp = app
            .oneshot(json_req(
                "POST",
                "/v1/metrics",
                &relabelling_custom_metric(&metric_key, &source_key, &sql),
            )?)
            .await?;
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "{shape} must be refused at save"
        );
    }
    let _ = ch
        .system_query(&format!("DROP TABLE IF EXISTS {table}"))
        .execute()
        .await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires live ClickHouse (INTEGRATION_TESTS_CLICKHOUSE_URL)"]
async fn another_tenants_identity_writes_leave_this_tenants_drilldown_snapshot_alone() -> TestResult
{
    use crate::domain::metric_definitions::EvidenceRelation;
    use crate::domain::metric_drilldown::{
        EvidenceSnapshot, evidence_snapshot_id, verify_evidence_snapshot,
    };
    use crate::domain::metric_results::test_ctx;

    let Some(ch) = live_ch_or_skip() else {
        return Ok(());
    };
    let (tenant, other_tenant) = (Uuid::now_v7(), Uuid::now_v7());
    let family = format!("test_{}", tenant.simple());
    let relation = format!("insight.{family}_metric_evidence");
    create_evidence_relation(&ch, &relation).await?;
    create_identity_journal(&ch).await?;
    let Some(evidence) = EvidenceRelation::parse(&format!("{family}_metric_evidence")) else {
        return Err("the evidence relation name must parse".into());
    };
    let (ctx, other_ctx) = (test_ctx(tenant), test_ctx(other_tenant));
    let pin = |ctx| {
        let (ch, evidence) = (ch.clone(), evidence.clone());
        async move {
            match evidence_snapshot_id(&ch, &ctx, &evidence).await {
                Ok(EvidenceSnapshot::Pinned(snapshot)) => Ok(snapshot),
                other => Err(anyhow::anyhow!("expected a pinned snapshot, got {other:?}")),
            }
        }
    };

    let result: anyhow::Result<()> = async {
        name_person(&ch, tenant, Uuid::now_v7(), "Ada").await?;
        let pinned = pin(ctx.clone()).await?;
        let counts = pinned.split(':').skip(1).collect::<Vec<_>>();
        anyhow::ensure!(
            counts.first() == Some(&"1"),
            "the snapshot must count only this tenant's one person, got {pinned}"
        );

        for name in ["Bob", "Cy", "Di"] {
            name_person(&ch, other_tenant, Uuid::now_v7(), name).await?;
        }
        ch.system_query(
            "INSERT INTO identity.identity_inputs (unique_key, insight_tenant_id, \
             insight_source_id, insight_source_type, value_type, value_field_name, \
             operation_type, _synced_at, _version) \
             SELECT ?, toUUID(?), generateUUIDv4(), 'test', 'email', 'email', 'upsert', \
                    now64(3), 9223372036854775807",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(other_tenant.to_string())
        .execute()
        .await?;
        let other_pinned = pin(other_ctx.clone()).await?;

        anyhow::ensure!(
            pin(ctx.clone()).await? == pinned,
            "another tenant's identity writes must not move this tenant's snapshot"
        );
        verify_evidence_snapshot(&ch, &ctx, &evidence, &pinned)
            .await
            .map_err(|e| anyhow::anyhow!("this tenant's cursor must stay valid: {e:?}"))?;
        anyhow::ensure!(
            other_pinned != pinned,
            "the other tenant pins its own snapshot, got {other_pinned}"
        );

        name_person(&ch, tenant, Uuid::now_v7(), "Eve").await?;
        anyhow::ensure!(
            verify_evidence_snapshot(&ch, &ctx, &evidence, &pinned)
                .await
                .is_err(),
            "this tenant's own identity writes still expire its cursor"
        );
        Ok(())
    }
    .await;
    let _ = ch
        .system_query(&format!("DROP TABLE IF EXISTS {relation}"))
        .execute()
        .await;
    result.map_err(Into::into)
}

#[cfg(test)]
mod audit;
