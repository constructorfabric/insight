use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::{Body, Bytes, to_bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::{Extension, Json, Router};
use insight_audit::{Action, Category, Envelope, Outcome, Record};
use serde_json::{Value, json};
use tokio::sync::mpsc::Receiver;
use toolkit::api::OpenApiRegistryImpl;
use tower::ServiceExt;
use uuid::Uuid;

use super::Store;
use crate::api::AppState;
use crate::domain::connector_catalog::{ConnectorCatalog, load};
use crate::domain::connector_schedules::{Instance, Tenant};
use crate::infra::instance_stub::InstanceStub;
use crate::test_support::{audited_caller, drain};

type R = Result<(), Box<dyn std::error::Error>>;
type Answer = (StatusCode, HeaderMap, Value);

type Roles = &'static [&'static str];

const ADMIN: Roles = &["a4d11000-0000-4000-8000-000000000001"];
const OWNER: Roles = &[
    "a4d11000-0000-4000-8000-000000000001",
    "a4d11000-0000-4000-8000-000000000003",
];
const OTHER: Roles = &["00000000-0000-4000-8000-000000000001"];
const TOKEN: &str = "example-github-token-6f1d";
const NEW_TOKEN: &str = "example-github-token-9a2c";
const TENANT_A: Uuid = Uuid::from_u128(0x0a);
const TENANT_B: Uuid = Uuid::from_u128(0x0b);
const PERSON: Uuid = Uuid::from_u128(0x5eed);
const MERGE_PATCH: &str = "application/merge-patch+json";
const ABSENT_LEDGER: &str =
    "Code: 60. DB::Exception: Table ingestion_history.sync_events does not exist. (UNKNOWN_TABLE)";
// WORKAROUND: the host that `clickhouse::test::Mock` hands out. The client then speaks RowBinary
// without a header, so the ledger stub can write the rows.
const MOCKED_CLICKHOUSE: &str = "http://mocked.clickhouse.test";

type Configured = Arc<std::sync::Mutex<Vec<[String; 3]>>>;
type Recorded = Arc<std::sync::Mutex<LedgerRows>>;

#[derive(Debug, Default)]
struct LedgerRows {
    results: Vec<[String; 6]>,
    finished: Vec<[String; 4]>,
    queries: Vec<String>,
}

struct Harness {
    stub: InstanceStub,
    configured: Configured,
    recorded: Recorded,
    state: Arc<AppState>,
    catalog: Arc<ConnectorCatalog>,
    store: Store,
    records: Receiver<Record>,
    upstream: tokio::task::JoinHandle<()>,
    ledger: tokio::task::JoinHandle<()>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.upstream.abort();
        self.ledger.abort();
    }
}

impl Harness {
    async fn start(roles: Roles) -> Result<Self, Box<dyn std::error::Error>> {
        Self::with_pauses(roles, Vec::new()).await
    }

    async fn with_pauses(
        roles: Roles,
        pauses: Vec<PauseRow>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", listener.local_addr()?);
        let held: Vec<Value> = roles.iter().map(|id| json!({"role_id": id})).collect();
        let upstream = Router::new().route(
            "/v1/me",
            get(move || async move { Json(json!({"roles": held})) }),
        );
        let upstream = tokio::spawn(async move {
            let _ = axum::serve(listener, upstream).await;
        });
        let configured = Configured::default();
        let recorded = Recorded::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let ledger_url = format!("{MOCKED_CLICKHOUSE}:{}", listener.local_addr()?.port());
        let ledger = Router::new()
            .fallback(any(ledger))
            .with_state((Arc::clone(&configured), Arc::clone(&recorded)));
        let ledger = tokio::spawn(async move {
            let _ = axum::serve(listener, ledger).await;
        });
        let stub = InstanceStub::start().await?;
        let (audit, records) = insight_audit::Emitter::recording(crate::api::AUDIT_SERVICE);
        let state = Arc::new(AppState {
            db: pause_reads(pauses),
            ch: insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                &ledger_url,
                "default",
            )),
            identity: insight_identity::IdentityClient::new(&url)?,
            cluster: stub.cluster(),
            schedule_slots: tokio::sync::Semaphore::new(4),
            status_slots: tokio::sync::Semaphore::new(4),
            schedule_db_timeout: crate::domain::connector_schedules::DB_TIMEOUT,
            audit,
        });
        let store: Store = Some(Arc::new(stub.store()));
        Ok(Self {
            stub,
            configured,
            recorded,
            state,
            catalog: Arc::new(load(false)?),
            store,
            records,
            upstream,
            ledger,
        })
    }

    async fn call(
        &self,
        tenant: Uuid,
        method: Method,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<Answer, Box<dyn std::error::Error>> {
        let ctx = audited_caller(tenant, PERSON, None)?;
        let app = super::super::build_operations(Router::new(), &OpenApiRegistryImpl::new())
            .layer(Extension(Arc::clone(&self.state)))
            .layer(Extension(Arc::clone(&self.catalog)))
            .layer(Extension(self.store.clone()))
            .layer(Extension(ctx));
        let media = if method == Method::PATCH {
            MERGE_PATCH
        } else {
            "application/json"
        };
        let mut request = Request::builder()
            .method(method)
            .uri(url)
            .header(header::AUTHORIZATION, "Bearer example-token");
        let typed = headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("Content-Type"));
        if body.is_some() && !typed {
            request = request.header(header::CONTENT_TYPE, media);
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request =
            request.body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))?;
        let response = app.oneshot(request).await?;
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = to_bytes(response.into_body(), usize::MAX).await?;
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)?
        };
        Ok((status, headers, value))
    }

    async fn create(
        &self,
        tenant: Uuid,
        body: Value,
    ) -> Result<Answer, Box<dyn std::error::Error>> {
        self.call(tenant, Method::POST, "/v1/connectors", &[], Some(body))
            .await
    }
}

fn put_string(out: &mut Vec<u8>, value: &str) {
    let mut length = value.len();
    while length >= 0x80 {
        out.push(u8::try_from(length & 0x7f).unwrap_or_default() | 0x80);
        length >>= 7;
    }
    out.push(u8::try_from(length).unwrap_or_default());
    out.extend_from_slice(value.as_bytes());
}

async fn ledger(
    State((configured, recorded)): State<(Configured, Recorded)>,
    uri: axum::http::Uri,
    sql: Bytes,
) -> Response {
    let instances = configured
        .lock()
        .map(|instances| instances.clone())
        .unwrap_or_default();
    let sql = String::from_utf8_lossy(&sql).into_owned();
    let scope = uri.query().unwrap_or_default();
    let Ok(mut recorded) = recorded.lock() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    recorded.queries.push(sql.clone());
    if instances.is_empty() {
        return (StatusCode::NOT_FOUND, ABSENT_LEDGER).into_response();
    }
    let bound = |connector: &str, source_id: &str| {
        !sql.contains("has(") || sql.contains(&format!("('{connector}','{source_id}')"))
    };
    let mut rows = Vec::new();
    if sql.contains("AS sealed_at") {
        put_string(&mut rows, "example-tick");
        rows.extend_from_slice(&0_i64.to_le_bytes());
    } else if sql.contains("AS interval_ms") {
        rows.extend_from_slice(&[0; 16]);
    } else if sql.contains("schedule_suspended") {
        let shown = instances.iter().filter(|[connector, tenant, source_id]| {
            scope.contains(tenant.as_str()) && bound(connector, source_id)
        });
        for instance in shown {
            for column in instance {
                put_string(&mut rows, column);
            }
            rows.push(0);
            put_string(&mut rows, "");
            put_string(&mut rows, "");
            rows.push(0);
        }
    } else if sql.contains("result_event") {
        let shown = recorded.results.iter().filter(|row| {
            scope.contains(row[1].as_str()) && sql.contains(&format!("'{}'", row[3]))
        });
        for column in shown.flatten() {
            put_string(&mut rows, column);
        }
    } else if sql.contains("finished_status") {
        let shown = recorded
            .finished
            .iter()
            .filter(|row| scope.contains(row[1].as_str()) && bound(&row[0], &row[2]));
        for column in shown.flatten() {
            put_string(&mut rows, column);
        }
    }
    rows.into_response()
}

type PauseRow = BTreeMap<&'static str, sea_orm::Value>;

// WORKAROUND: a mock database answers a fixed number of reads. Each instance list reads the pauses once.
fn pause_reads(pauses: Vec<PauseRow>) -> sea_orm::DatabaseConnection {
    const LISTS_PER_TEST: usize = 64;
    sea_orm::MockDatabase::new(sea_orm::DatabaseBackend::MySql)
        .append_query_results(std::iter::repeat_n(pauses, LISTS_PER_TEST))
        .into_connection()
}

fn pause(source_id: Option<&str>, manual: bool, technical: bool) -> PauseRow {
    pause_of(
        source_id.map(|source_id| ("github", source_id)),
        manual,
        technical,
    )
}

fn pause_of(instance: Option<(&str, &str)>, manual: bool, technical: bool) -> PauseRow {
    BTreeMap::from([
        (
            "connector",
            instance.map(|(connector, _)| connector.to_owned()).into(),
        ),
        (
            "source_id",
            instance.map(|(_, source_id)| source_id.to_owned()).into(),
        ),
        ("manual", u64::from(manual).into()),
        ("legacy", 0_u64.into()),
        ("technical", u64::from(technical).into()),
    ])
}

fn path_of(instance: &Value) -> String {
    let text = |key: &str| instance[key].as_str().unwrap_or_default().to_owned();
    format!("/v1/connectors/{}/{}", text("connector"), text("source_id"))
}

fn github() -> Value {
    json!({
        "connector": "github",
        "display_name": "Example Org",
        "fields": {
            "github_token": TOKEN,
            "github_organizations": ["example-org"],
            "github_start_date": "2026-01-15",
        }
    })
}

fn named(display_name: &str) -> Value {
    let mut body = github();
    body["display_name"] = json!(display_name);
    body
}

fn github_secret(source_id: &str) -> Value {
    json!({
        "apiVersion": "v1", "kind": "Secret",
        "metadata": {
            "name": format!("insight-c-{TENANT_A}-{source_id}"),
            "labels": {
                "app.kubernetes.io/part-of": "insight",
                "insight.cyberfabric.com/tenant": TENANT_A.to_string(),
                "insight.cyberfabric.com/managed-by": "connectors-api"
            },
            "annotations": {
                "insight.cyberfabric.com/connector": "github",
                "insight.cyberfabric.com/source-id": source_id
            }
        },
        "data": {}
    })
}

fn etag(headers: &HeaderMap) -> Result<String, Box<dyn std::error::Error>> {
    Ok(headers
        .get(header::ETAG)
        .ok_or("missing ETag")?
        .to_str()?
        .to_owned())
}

fn events(records: &mut Receiver<Record>) -> Result<Vec<Envelope>, serde_json::Error> {
    drain(records).iter().map(Record::envelope).collect()
}

fn violations(body: &Value) -> Vec<String> {
    body["context"]["field_violations"]
        .as_array()
        .map(|violations| {
            violations
                .iter()
                .filter_map(|violation| violation["field"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn an_owner_adds_changes_and_deletes_an_instance() -> R {
    let harness = Harness::start(OWNER).await?;

    let (status, headers, created) = harness.create(TENANT_A, github()).await?;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["status"], json!({"state": "checking"}));
    assert_eq!(created["secret_fields"]["github_token"]["set"], true);
    let first = etag(&headers)?;
    assert_eq!(
        first,
        format!("\"{}\"", created["revision"].as_str().ok_or("revision")?)
    );

    let url = &path_of(&created);
    let (status, _, listed) = harness
        .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
        .await?;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["instances"][0]["source_id"], created["source_id"]);
    assert_eq!(listed["instances"][0]["revision"], created["revision"]);
    let (status, headers, _) = harness.call(TENANT_A, Method::GET, url, &[], None).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(etag(&headers)?, first);

    let patch = json!({"display_name": "Renamed", "fields": {"github_token": NEW_TOKEN}});
    let (status, headers, changed) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            url,
            &[("If-Match", &first)],
            Some(patch),
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["display_name"], "Renamed");
    assert_eq!(changed["status"], json!({"state": "checking"}));
    let second = etag(&headers)?;
    assert_ne!(second, first);
    let secrets = harness.stub.secrets().await;
    assert_eq!(
        secrets[0]["data"]["github_token"],
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, NEW_TOKEN)
    );
    assert!(secrets[0]["data"]["github_organizations"].is_string());

    let (status, _, _) = harness
        .call(
            TENANT_A,
            Method::DELETE,
            url,
            &[("If-Match", &second)],
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(harness.stub.secrets().await.is_empty());
    let runs: Vec<Value> = harness.stub.submitted().await;
    assert_eq!(runs.len(), 3, "one reconcile run after each write");
    Ok(())
}

#[tokio::test]
async fn an_admin_of_another_tenant_cannot_reach_the_instance() -> R {
    let harness = Harness::start(OWNER).await?;
    let (_, headers, created) = harness.create(TENANT_A, github()).await?;
    let url = &path_of(&created);
    let revision = etag(&headers)?;

    let (list_status, _, listed) = harness
        .call(TENANT_B, Method::GET, "/v1/connectors", &[], None)
        .await?;
    let (get_status, _, _) = harness.call(TENANT_B, Method::GET, url, &[], None).await?;
    let (patch_status, _, _) = harness
        .call(
            TENANT_B,
            Method::PATCH,
            url,
            &[("If-Match", &revision)],
            Some(json!({"fields": {"github_token": NEW_TOKEN}})),
        )
        .await?;
    let (delete_status, _, _) = harness
        .call(
            TENANT_B,
            Method::DELETE,
            url,
            &[("If-Match", &revision)],
            None,
        )
        .await?;

    assert_eq!(list_status, StatusCode::OK);
    assert_eq!(listed, json!({"instances": []}));
    assert_eq!(get_status, StatusCode::NOT_FOUND);
    assert_eq!(patch_status, StatusCode::NOT_FOUND);
    assert_eq!(delete_status, StatusCode::NOT_FOUND);
    let secrets = harness.stub.secrets().await;
    assert_eq!(secrets.len(), 1);
    assert_eq!(
        secrets[0]["metadata"]["resourceVersion"],
        created["revision"]
    );
    Ok(())
}

#[tokio::test]
async fn a_change_and_a_delete_need_the_current_etag() -> R {
    let harness = Harness::start(OWNER).await?;
    let (_, _, created) = harness.create(TENANT_A, github()).await?;
    let url = &path_of(&created);
    let patch = || Some(json!({"display_name": "Renamed"}));

    for (headers, expected) in [
        (vec![], StatusCode::PRECONDITION_REQUIRED),
        (
            vec![("If-Match", "\"999\"")],
            StatusCode::PRECONDITION_FAILED,
        ),
        (vec![("If-Match", "W/\"1\"")], StatusCode::BAD_REQUEST),
    ] {
        let (status, _, body) = harness
            .call(TENANT_A, Method::PATCH, url, &headers, patch())
            .await?;
        assert_eq!(status, expected, "PATCH {headers:?}: {body}");
        let (status, _, body) = harness
            .call(TENANT_A, Method::DELETE, url, &headers, None)
            .await?;
        assert_eq!(status, expected, "DELETE {headers:?}: {body}");
    }
    assert_eq!(harness.stub.secrets().await.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_connector_can_be_added_again_at_once_after_the_delete_of_its_last_instance() -> R {
    let harness = Harness::start(OWNER).await?;
    let (_, headers, first) = harness.create(TENANT_A, github()).await?;
    let first_id = first["source_id"].as_str().ok_or("source_id")?;
    harness.configured.lock().map_err(|_| "ledger")?.push([
        "github".to_owned(),
        TENANT_A.to_string(),
        first_id.to_owned(),
    ]);

    let (deleted, _, _) = harness
        .call(
            TENANT_A,
            Method::DELETE,
            &path_of(&first),
            &[("If-Match", &etag(&headers)?)],
            None,
        )
        .await?;
    let (_, _, after_delete) = harness
        .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
        .await?;
    let (added, _, second) = harness.create(TENANT_A, github()).await?;
    let (_, _, after_create) = harness
        .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
        .await?;

    assert_eq!(deleted, StatusCode::NO_CONTENT);
    assert_eq!(after_delete, json!({"instances": []}));
    assert_eq!(added, StatusCode::CREATED, "{second}");
    assert_ne!(second["source_id"], first["source_id"]);
    let listed = after_create["instances"].as_array().ok_or("instances")?;
    assert_eq!(listed.len(), 1, "{after_create}");
    assert_eq!(listed[0]["source_id"], second["source_id"]);
    Ok(())
}

fn conflict_code(body: &Value) -> &Value {
    &body["context"]["violations"][0]["type"]
}

#[tokio::test]
async fn a_create_sent_again_after_a_lost_response_makes_no_second_instance() -> R {
    let harness = Harness::start(OWNER).await?;
    let (first, _, created) = harness.create(TENANT_A, github()).await?;

    let (again, _, refused) = harness.create(TENANT_A, github()).await?;

    assert_eq!(first, StatusCode::CREATED, "{created}");
    assert_eq!(again, StatusCode::CONFLICT, "{refused}");
    assert_eq!(conflict_code(&refused), "DISPLAY_NAME_IN_USE");
    assert_eq!(harness.stub.secrets().await.len(), 1);
    assert_eq!(harness.stub.submitted().await.len(), 1);
    Ok(())
}

#[tokio::test]
async fn two_creates_with_one_name_at_the_same_moment_make_one_instance() -> R {
    let harness = Harness::start(OWNER).await?;

    let answers =
        futures_util::future::try_join_all((0..8).map(|_| harness.create(TENANT_A, github())))
            .await?;

    let created = answers
        .iter()
        .filter(|(status, _, _)| *status == StatusCode::CREATED)
        .count();
    assert_eq!(created, 1, "{answers:?}");
    assert_eq!(harness.stub.secrets().await.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_name_is_taken_only_by_an_api_instance_of_the_same_connector_and_tenant() -> R {
    let harness = Harness::start(OWNER).await?;
    let mut operator = github_secret("operated");
    operator["metadata"]["labels"]
        .as_object_mut()
        .ok_or("labels")?
        .remove("insight.cyberfabric.com/managed-by");
    operator["metadata"]["annotations"]["insight.cyberfabric.com/display-name"] = json!("Operated");
    harness.stub.put_secret(operator).await;
    harness.create(TENANT_A, github()).await?;
    let mut directory = active_directory(json!({}));
    directory["display_name"] = json!("Example Org");

    for (case, tenant, body, expected) in [
        (
            "same name",
            TENANT_A,
            named("Example Org"),
            StatusCode::CONFLICT,
        ),
        (
            "other case and spaces",
            TENANT_A,
            named("  EXAMPLE org "),
            StatusCode::CONFLICT,
        ),
        (
            "name of an operator instance",
            TENANT_A,
            named("Operated"),
            StatusCode::CREATED,
        ),
        ("other connector", TENANT_A, directory, StatusCode::CREATED),
        (
            "other tenant",
            TENANT_B,
            named("Example Org"),
            StatusCode::CREATED,
        ),
    ] {
        let (status, _, answer) = harness.create(tenant, body).await?;
        assert_eq!(status, expected, "{case}: {answer}");
    }
    Ok(())
}

#[tokio::test]
async fn a_rename_takes_no_name_of_another_instance_and_can_change_its_own() -> R {
    let harness = Harness::start(OWNER).await?;
    harness.create(TENANT_A, named("First")).await?;
    let (_, headers, second) = harness.create(TENANT_A, named("Second")).await?;
    let url = path_of(&second);
    let mut revision = etag(&headers)?;

    for (name, expected) in [
        ("first", StatusCode::CONFLICT),
        ("Second", StatusCode::OK),
        ("SECOND", StatusCode::OK),
        ("Third", StatusCode::OK),
    ] {
        let (status, headers, body) = harness
            .call(
                TENANT_A,
                Method::PATCH,
                &url,
                &[("If-Match", &revision)],
                Some(json!({"display_name": name})),
            )
            .await?;
        assert_eq!(status, expected, "{name}: {body}");
        if status == StatusCode::OK {
            assert_eq!(body["display_name"], name);
            revision = etag(&headers)?;
        } else {
            assert_eq!(conflict_code(&body), "DISPLAY_NAME_IN_USE");
        }
    }
    Ok(())
}

#[tokio::test]
async fn two_renames_to_one_name_at_the_same_moment_rename_one_instance() -> R {
    let harness = Harness::start(OWNER).await?;
    let (_, first_headers, first) = harness.create(TENANT_A, named("First")).await?;
    let (_, second_headers, second) = harness.create(TENANT_A, named("Second")).await?;
    let (first_url, first_revision) = (path_of(&first), etag(&first_headers)?);
    let (second_url, second_revision) = (path_of(&second), etag(&second_headers)?);

    let rename = |url, revision| {
        harness.call(
            TENANT_A,
            Method::PATCH,
            url,
            revision,
            Some(json!({"display_name": "Shared"})),
        )
    };
    let first_match = [("If-Match", first_revision.as_str())];
    let second_match = [("If-Match", second_revision.as_str())];
    let (first, second) = futures_util::future::try_join(
        rename(first_url.as_str(), first_match.as_slice()),
        rename(second_url.as_str(), second_match.as_slice()),
    )
    .await?;

    let mut answers = [first, second];
    answers.sort_by_key(|(status, _, _)| *status);
    let [(renamed, _, _), (refused, _, problem)] = &answers;
    assert_eq!(
        (*renamed, *refused),
        (StatusCode::OK, StatusCode::CONFLICT),
        "{answers:?}"
    );
    assert_eq!(conflict_code(problem), "DISPLAY_NAME_IN_USE");
    Ok(())
}

#[tokio::test]
async fn a_create_changes_no_instance_that_an_operator_made() -> R {
    let harness = Harness::start(OWNER).await?;
    let mut operator = github_secret("github");
    operator["metadata"]["name"] = json!("insight-github-github");
    operator["metadata"]["labels"]
        .as_object_mut()
        .ok_or("labels")?
        .remove("insight.cyberfabric.com/managed-by");
    harness.stub.put_secret(operator.clone()).await;
    harness.configured.lock().map_err(|_| "ledger")?.push([
        "github".to_owned(),
        TENANT_A.to_string(),
        "github-example-org".to_owned(),
    ]);

    let (status, _, created) = harness.create(TENANT_A, github()).await?;

    assert_eq!(status, StatusCode::CREATED, "{created}");
    let secrets = harness.stub.secrets().await;
    assert_eq!(secrets.len(), 2);
    let stored = secrets
        .iter()
        .find(|secret| secret["metadata"]["name"] == "insight-github-github")
        .ok_or("operator Secret")?;
    assert_eq!(stored["data"], operator["data"]);
    for operated in ["github", "github-example-org"] {
        assert_ne!(created["source_id"], operated);
    }
    Ok(())
}

#[tokio::test]
async fn an_operator_instance_is_listed_read_only_and_refuses_a_change() -> R {
    let harness = Harness::start(OWNER).await?;
    harness
        .stub
        .put_secret(json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": {
                "name": "insight-jira-main",
                "labels": {
                    "app.kubernetes.io/part-of": "insight",
                    "insight.cyberfabric.com/tenant": TENANT_A.to_string()
                },
                "annotations": {
                    "insight.cyberfabric.com/connector": "jira",
                    "insight.cyberfabric.com/source-id": "jira-main"
                }
            },
            "data": {}
        }))
        .await;
    let url = "/v1/connectors/jira/jira-main";

    let (_, _, listed) = harness
        .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
        .await?;
    let (patch, _, _) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            url,
            &[("If-Match", "\"1\"")],
            Some(json!({})),
        )
        .await?;
    let (delete, _, _) = harness
        .call(
            TENANT_A,
            Method::DELETE,
            url,
            &[("If-Match", "\"1\"")],
            None,
        )
        .await?;

    let row = &listed["instances"][0];
    assert_eq!(row["managed_by"], "operator");
    assert_eq!(row["read_only"], true);
    assert_eq!(row["revision"], Value::Null);
    assert_eq!(patch, StatusCode::CONFLICT);
    assert_eq!(delete, StatusCode::CONFLICT);
    assert_eq!(harness.stub.secrets().await.len(), 1);
    assert_eq!(harness.stub.workflows().await, Vec::<Value>::new());
    Ok(())
}

#[tokio::test]
async fn an_instance_of_a_connector_the_portal_cannot_configure_refuses_a_change() -> R {
    let harness = Harness::start(OWNER).await?;
    harness
        .stub
        .put_secret(json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": {
                "name": "insight-c-gitlab-example",
                "labels": {
                    "app.kubernetes.io/part-of": "insight",
                    "insight.cyberfabric.com/tenant": TENANT_A.to_string(),
                    "insight.cyberfabric.com/managed-by": "connectors-api"
                },
                "annotations": {
                    "insight.cyberfabric.com/connector": "gitlab",
                    "insight.cyberfabric.com/source-id": "gitlab-example"
                }
            },
            "data": {}
        }))
        .await;
    let url = "/v1/connectors/gitlab/gitlab-example";

    let (_, _, listed) = harness
        .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
        .await?;
    let (patch, _, _) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            url,
            &[("If-Match", "\"1\"")],
            Some(json!({"display_name": "Renamed"})),
        )
        .await?;
    let (delete, _, _) = harness
        .call(
            TENANT_A,
            Method::DELETE,
            url,
            &[("If-Match", "\"1\"")],
            None,
        )
        .await?;

    let row = &listed["instances"][0];
    assert_eq!(row["read_only"], true, "{row}");
    assert_eq!(row["revision"], Value::Null, "{row}");
    assert_eq!(patch, StatusCode::CONFLICT);
    assert_eq!(delete, StatusCode::CONFLICT);
    assert_eq!(harness.stub.secrets().await.len(), 1);
    assert!(harness.stub.submitted().await.is_empty());
    Ok(())
}

fn base64(bytes: &[u8]) -> String {
    base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes)
}

#[tokio::test]
async fn a_change_keeps_every_stored_key_that_it_does_not_change() -> R {
    let harness = Harness::start(OWNER).await?;
    let data = json!({
        "github_token": base64(TOKEN.as_bytes()),
        "github_organizations": base64(br#"["example-org"]"#),
        "github_start_date": base64(b"2026-01-15"),
        "github_operator_setting": base64(b"example-operator-value"),
        "github_binary_setting": base64(&[0xff, 0xfe, 0x00]),
    });
    harness
        .stub
        .put_secret(json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": {
                "name": format!("insight-c-{TENANT_A}-github-github-example"),
                "labels": {
                    "app.kubernetes.io/part-of": "insight",
                    "insight.cyberfabric.com/tenant": TENANT_A.to_string(),
                    "insight.cyberfabric.com/managed-by": "connectors-api"
                },
                "annotations": {
                    "insight.cyberfabric.com/connector": "github",
                    "insight.cyberfabric.com/source-id": "github-example"
                }
            },
            "data": data
        }))
        .await;
    let url = "/v1/connectors/github/github-example";

    for patch in [
        json!({"fields": {"github_operator_setting": "example-new-value"}}),
        json!({"fields": {"github_operator_setting": null}}),
    ] {
        let (status, _, body) = harness
            .call(
                TENANT_A,
                Method::PATCH,
                url,
                &[("If-Match", "\"1\"")],
                Some(patch.clone()),
            )
            .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{patch}: {body}");
        assert_eq!(violations(&body), ["github_operator_setting"], "{patch}");
    }
    let (status, _, body) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            url,
            &[("If-Match", "\"1\"")],
            Some(json!({"fields": {"github_token": NEW_TOKEN}})),
        )
        .await?;

    assert_eq!(status, StatusCode::OK, "{body}");
    let written = &harness.stub.secrets().await[0]["data"];
    assert_eq!(written["github_token"], base64(NEW_TOKEN.as_bytes()));
    for key in [
        "github_organizations",
        "github_start_date",
        "github_operator_setting",
        "github_binary_setting",
    ] {
        assert_eq!(written[key], data[key], "{key}");
    }
    Ok(())
}

#[tokio::test]
async fn a_change_keeps_a_catalog_value_that_is_not_text_until_it_names_the_key() -> R {
    let harness = Harness::start(OWNER).await?;
    let binary = base64(&[0xff, 0xfe, 0x00]);
    harness
        .stub
        .put_secret(json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": {
                "name": format!("insight-c-{TENANT_A}-jira-example"),
                "labels": {
                    "app.kubernetes.io/part-of": "insight",
                    "insight.cyberfabric.com/tenant": TENANT_A.to_string(),
                    "insight.cyberfabric.com/managed-by": "connectors-api"
                },
                "annotations": {
                    "insight.cyberfabric.com/connector": "jira",
                    "insight.cyberfabric.com/source-id": "jira-example"
                }
            },
            "data": {
                "jira_instance_url": base64(b"https://example.atlassian.net"),
                "jira_email": base64(b"user@example.com"),
                "jira_api_token": base64(b"example-jira-token"),
                "jira_story_points_field_id": binary,
            }
        }))
        .await;
    let url = "/v1/connectors/jira/jira-example";

    let (status, headers, body) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            url,
            &[("If-Match", "\"1\"")],
            Some(json!({"fields": {"jira_start_date": "2026-02-01"}})),
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let data = &harness.stub.secrets().await[0]["data"];
    assert_eq!(data["jira_story_points_field_id"], binary);
    assert_eq!(data["jira_start_date"], base64(b"2026-02-01"));

    let (status, _, body) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            url,
            &[("If-Match", &etag(&headers)?)],
            Some(json!({"fields": {"jira_story_points_field_id": "customfield_10016"}})),
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let data = &harness.stub.secrets().await[0]["data"];
    assert_eq!(
        data["jira_story_points_field_id"],
        base64(b"customfield_10016")
    );
    Ok(())
}

#[tokio::test]
async fn a_required_secret_that_is_not_text_counts_as_set_in_a_change_of_another_field() -> R {
    let harness = Harness::start(OWNER).await?;
    let binary = base64(&[0xff, 0xfe, 0x00]);
    harness
        .stub
        .put_secret(json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": {
                "name": format!("insight-c-{TENANT_A}-jira-example"),
                "labels": {
                    "app.kubernetes.io/part-of": "insight",
                    "insight.cyberfabric.com/tenant": TENANT_A.to_string(),
                    "insight.cyberfabric.com/managed-by": "connectors-api"
                },
                "annotations": {
                    "insight.cyberfabric.com/connector": "jira",
                    "insight.cyberfabric.com/source-id": "jira-example"
                }
            },
            "data": {
                "jira_instance_url": base64(b"https://example.atlassian.net"),
                "jira_email": base64(b"user@example.com"),
                "jira_api_token": binary,
            }
        }))
        .await;
    let url = "/v1/connectors/jira/jira-example";

    let (_, _, served) = harness.call(TENANT_A, Method::GET, url, &[], None).await?;
    let (status, headers, body) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            url,
            &[("If-Match", "\"1\"")],
            Some(json!({"display_name": "Renamed"})),
        )
        .await?;
    let (cleared, _, cleared_body) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            url,
            &[("If-Match", &etag(&headers).unwrap_or_default())],
            Some(json!({"fields": {"jira_api_token": null}})),
        )
        .await?;

    assert_eq!(
        served["secret_fields"]["jira_api_token"]["set"], true,
        "{served}"
    );
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        harness.stub.secrets().await[0]["data"]["jira_api_token"],
        binary
    );
    assert_eq!(cleared, StatusCode::BAD_REQUEST, "{cleared_body}");
    assert_eq!(violations(&cleared_body), ["jira_api_token"]);
    Ok(())
}

#[tokio::test]
async fn a_changed_address_needs_the_secrets_again_in_the_same_change() -> R {
    const JIRA_TOKEN: &str = "example-jira-token-3e7b";
    let harness = Harness::start(OWNER).await?;
    let jira = json!({
        "connector": "jira",
        "display_name": "Example Jira",
        "fields": {
            "jira_instance_url": "https://example.atlassian.net",
            "jira_email": "user@example.com",
            "jira_api_token": JIRA_TOKEN,
        }
    });
    let (_, headers, created) = harness.create(TENANT_A, jira).await?;
    let mut revision = etag(&headers)?;
    let url = &path_of(&created);
    let elsewhere = "https://elsewhere.example.com";

    for (fields, refused) in [
        (
            json!({"jira_instance_url": elsewhere}),
            vec!["jira_api_token"],
        ),
        (
            json!({"jira_instance_url": elsewhere, "jira_email": "other@example.com"}),
            vec!["jira_api_token"],
        ),
        (
            json!({"jira_instance_url": "https://example.atlassian.net"}),
            vec![],
        ),
        (
            json!({"jira_email": "other@example.com"}),
            vec!["jira_api_token"],
        ),
        (json!({"jira_start_date": "2026-02-01"}), vec![]),
        (
            json!({"jira_instance_url": elsewhere, "jira_api_token": "example-jira-token-5c1d"}),
            vec![],
        ),
    ] {
        let patch = json!({"fields": fields});
        let (status, headers, body) = harness
            .call(
                TENANT_A,
                Method::PATCH,
                url,
                &[("If-Match", &revision)],
                Some(patch.clone()),
            )
            .await?;
        assert!(!body.to_string().contains(JIRA_TOKEN), "{body}");
        if refused.is_empty() {
            assert_eq!(status, StatusCode::OK, "{patch}: {body}");
            revision = etag(&headers)?;
        } else {
            assert_eq!(status, StatusCode::BAD_REQUEST, "{patch}: {body}");
            assert_eq!(violations(&body), refused, "{patch}");
        }
    }
    let secrets = harness.stub.secrets().await;
    assert_eq!(
        secrets[0]["data"]["jira_instance_url"],
        base64(elsewhere.as_bytes())
    );
    Ok(())
}

fn active_directory(fields: Value) -> Value {
    let mut body = json!({
        "connector": "active-directory",
        "display_name": "Example Directory",
        "fields": {
            "ad_server_host": "dc1.example.com",
            "ad_bind_dn": "CN=svc-insight,DC=example,DC=com",
            "ad_bind_password": "example-bind-password",
            "ad_search_base": "DC=example,DC=com",
        }
    });
    if let (Some(base), Value::Object(fields)) = (body["fields"].as_object_mut(), fields) {
        base.extend(fields);
    }
    body
}

#[tokio::test]
async fn a_changed_port_tls_switch_or_bind_account_needs_the_secrets_again() -> R {
    const PASSWORD: &str = "example-bind-password-8d2f";
    let harness = Harness::start(OWNER).await?;
    let typed = json!({"ad_port": 636, "ad_use_ssl": true});
    let (_, headers, created) = harness.create(TENANT_A, active_directory(typed)).await?;
    let mut revision = etag(&headers)?;
    let url = &path_of(&created);

    for (fields, refused) in [
        (json!({"ad_use_ssl": false}), vec!["ad_bind_password"]),
        (json!({"ad_port": 389}), vec!["ad_bind_password"]),
        (json!({"ad_port": null}), vec!["ad_bind_password"]),
        (
            json!({"ad_bind_dn": "CN=other,DC=example,DC=com"}),
            vec!["ad_bind_password"],
        ),
        (json!({"ad_port": 636, "ad_use_ssl": true}), vec![]),
        (
            json!({"ad_use_ssl": false, "ad_bind_password": PASSWORD}),
            vec![],
        ),
    ] {
        let patch = json!({"fields": fields});
        let (status, headers, body) = harness
            .call(
                TENANT_A,
                Method::PATCH,
                url,
                &[("If-Match", &revision)],
                Some(patch.clone()),
            )
            .await?;
        if refused.is_empty() {
            assert_eq!(status, StatusCode::OK, "{patch}: {body}");
            revision = etag(&headers)?;
        } else {
            assert_eq!(status, StatusCode::BAD_REQUEST, "{patch}: {body}");
            assert_eq!(violations(&body), refused, "{patch}");
        }
    }
    let data = &harness.stub.secrets().await[0]["data"];
    assert_eq!(data["ad_use_ssl"], base64(b"false"));
    assert_eq!(data["ad_bind_password"], base64(PASSWORD.as_bytes()));
    Ok(())
}

#[tokio::test]
async fn a_number_or_a_boolean_is_sent_and_served_as_its_json_type_and_stored_as_text() -> R {
    let harness = Harness::start(OWNER).await?;
    for (fields, refused) in [
        (json!({"ad_port": "636"}), "ad_port"),
        (json!({"ad_port": 636.5}), "ad_port"),
        (json!({"ad_use_ssl": "true"}), "ad_use_ssl"),
        (json!({"ad_page_size": 0}), "ad_page_size"),
    ] {
        let (status, _, body) = harness
            .create(TENANT_A, active_directory(fields.clone()))
            .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{fields}: {body}");
        assert_eq!(violations(&body), [refused], "{fields}");
    }

    let typed = json!({"ad_port": 636, "ad_use_ssl": true, "ad_page_size": 500});
    let (status, headers, created) = harness
        .create(TENANT_A, active_directory(typed.clone()))
        .await?;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let url = &path_of(&created);
    let (_, _, read) = harness.call(TENANT_A, Method::GET, url, &[], None).await?;
    for key in ["ad_port", "ad_use_ssl", "ad_page_size"] {
        assert_eq!(created["fields"][key], typed[key], "create {key}");
        assert_eq!(read["fields"][key], typed[key], "read {key}");
    }
    let data = &harness.stub.secrets().await[0]["data"];
    assert_eq!(data["ad_port"], base64(b"636"));
    assert_eq!(data["ad_use_ssl"], base64(b"true"));

    let revision = etag(&headers)?;
    let (status, _, body) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            url,
            &[("If-Match", &revision)],
            Some(json!({"fields": {"ad_search_base": null}})),
        )
        .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(violations(&body), ["ad_search_base"]);
    let patch = json!({"fields": {
        "ad_port": 389,
        "ad_use_ssl": false,
        "ad_page_size": null,
        "ad_bind_password": "example-bind-password",
    }});
    let (status, _, changed) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            url,
            &[("If-Match", &revision)],
            Some(patch),
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["fields"]["ad_port"], 389);
    assert_eq!(changed["fields"]["ad_use_ssl"], false);
    assert_eq!(changed["fields"]["ad_page_size"], Value::Null);
    let data = &harness.stub.secrets().await[0]["data"];
    assert_eq!(data["ad_port"], base64(b"389"));
    assert_eq!(data["ad_use_ssl"], base64(b"false"));
    assert_eq!(data["ad_page_size"], Value::Null);
    Ok(())
}

#[tokio::test]
async fn a_tenant_with_20_instances_cannot_add_another() -> R {
    let harness = Harness::start(OWNER).await?;
    for index in 0..20 {
        let (status, _, body) = harness
            .create(TENANT_A, named(&format!("Example {index}")))
            .await?;
        assert_eq!(status, StatusCode::CREATED, "{index}: {body}");
    }

    let (status, _, body) = harness.create(TENANT_A, github()).await?;
    let (other_tenant, _, _) = harness.create(TENANT_B, github()).await?;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(other_tenant, StatusCode::CREATED);
    Ok(())
}

#[tokio::test]
async fn a_form_with_problems_names_each_field_and_writes_nothing() -> R {
    let harness = Harness::start(OWNER).await?;
    let cases = [
        (
            json!({"connector": "gitlab", "display_name": "Example"}),
            vec!["connector"],
        ),
        (
            json!({"connector": "zoom-joined", "display_name": "Example"}),
            vec!["connector"],
        ),
        (
            json!({"connector": "no-such-connector", "display_name": "Example"}),
            vec!["connector"],
        ),
        (
            json!({
                "connector": "github",
                "display_name": " ",
                "fields": {
                    "github_organizations": "example-org",
                    "github_start_date": "15.01.2026",
                    "insight_tenant_id": TENANT_B.to_string(),
                }
            }),
            vec![
                "display_name",
                "github_organizations",
                "github_start_date",
                "github_token",
                "insight_tenant_id",
            ],
        ),
    ];

    for (body, expected) in cases {
        let (status, _, answer) = harness.create(TENANT_A, body.clone()).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
        assert_eq!(violations(&answer), expected, "{body}");
    }
    let (status, _, _) = harness
        .call(
            TENANT_A,
            Method::POST,
            "/v1/connectors",
            &[("Content-Type", "text/plain")],
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(harness.stub.secrets().await.is_empty());
    assert!(harness.stub.submitted().await.is_empty());
    Ok(())
}

#[tokio::test]
async fn an_instance_whose_sync_cron_workflow_carries_its_revision_works_without_a_result() -> R {
    let harness = Harness::start(OWNER).await?;
    let tenant = Tenant::parse(TENANT_A).ok_or("tenant")?;
    let mut source_ids = Vec::new();
    for (name, applied) in [("Applied", None), ("Not applied", Some("0"))] {
        let (status, _, created) = harness.create(TENANT_A, named(name)).await?;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let revision = created["revision"].as_str().ok_or("revision")?;
        let source_id = created["source_id"].as_str().ok_or("source_id")?;
        let instance = Instance::parse("github", source_id)?;
        harness
            .stub
            .put_cron_workflow(json!({
                "apiVersion": "argoproj.io/v1alpha1", "kind": "CronWorkflow",
                "metadata": {
                    "name": instance.workflow_name(tenant)?,
                    "labels": {
                        "app.kubernetes.io/component": "connector-sync",
                        "insight.cyberfabric.com/tenant": TENANT_A.to_string(),
                        "insight.cyberfabric.com/connector": "github",
                        "insight.cyberfabric.com/source-id": source_id,
                        "insight.cyberfabric.com/secret-revision": applied.unwrap_or(revision),
                    }
                },
                "spec": {"schedules": ["0 5 * * *"]}
            }))
            .await;
        source_ids.push(source_id.to_owned());
    }

    let (status, _, listed) = harness
        .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
        .await?;

    assert_eq!(status, StatusCode::OK, "{listed}");
    let state_of = |source_id: &str| {
        listed["instances"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["source_id"] == source_id))
            .map(|row| row["status"]["state"].clone())
    };
    assert_eq!(state_of(&source_ids[0]), Some(json!("working")), "{listed}");
    assert_eq!(
        state_of(&source_ids[1]),
        Some(json!("checking")),
        "{listed}"
    );
    Ok(())
}

#[tokio::test]
async fn an_instance_with_working_settings_shows_the_pause_the_admin_cannot_lift_first() -> R {
    let pauses = vec![
        pause(Some("paused"), true, false),
        pause(Some("both"), true, true),
        pause(None, false, false),
    ];
    let harness = Harness::with_pauses(OWNER, pauses).await?;
    let tenant = Tenant::parse(TENANT_A).ok_or("tenant")?;
    for source_id in ["paused", "both", "free"] {
        harness.stub.put_secret(github_secret(source_id)).await;
        let secrets = harness.stub.secrets().await;
        let revision = secrets
            .iter()
            .find(|secret| {
                secret["metadata"]["annotations"]["insight.cyberfabric.com/source-id"] == source_id
            })
            .map(|secret| secret["metadata"]["resourceVersion"].clone())
            .ok_or("revision")?;
        harness
            .stub
            .put_cron_workflow(json!({
                "apiVersion": "argoproj.io/v1alpha1", "kind": "CronWorkflow",
                "metadata": {
                    "name": Instance::parse("github", source_id)?.workflow_name(tenant)?,
                    "labels": {
                        "app.kubernetes.io/component": "connector-sync",
                        "insight.cyberfabric.com/tenant": TENANT_A.to_string(),
                        "insight.cyberfabric.com/secret-revision": revision,
                    }
                },
                "spec": {"schedules": ["0 5 * * *"]}
            }))
            .await;
    }

    let (_, _, listed) = harness
        .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
        .await?;

    let status_of = |source_id: &str| {
        listed["instances"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["source_id"] == source_id))
            .map(|row| row["status"].clone())
    };
    let actions_of = |source_id: &str| {
        listed["instances"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["source_id"] == source_id))
            .map(|row| row["actions"].clone())
    };
    for (source_id, status, actions) in [
        (
            "paused",
            json!({"state": "paused", "cause": "admin"}),
            json!(["resume"]),
        ),
        (
            "both",
            json!({"state": "paused", "cause": "upgrade"}),
            json!(["resume"]),
        ),
        (
            "free",
            json!({"state": "working"}),
            json!(["sync_now", "pause"]),
        ),
    ] {
        assert_eq!(status_of(source_id), Some(status), "{source_id}: {listed}");
        assert_eq!(
            actions_of(source_id),
            Some(actions),
            "{source_id}: {listed}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_failed_run_submit_still_saves_the_instance_as_checking() -> R {
    let harness = Harness::start(OWNER).await?;
    harness.stub.refuse_workflows().await;

    let (status, _, created) = harness.create(TENANT_A, github()).await?;

    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["status"], json!({"state": "checking"}));
    assert_eq!(harness.stub.secrets().await.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_failed_delete_of_the_older_runs_still_submits_the_run_and_answers_checking() -> R {
    for refused in ["list", "delete"] {
        let harness = Harness::start(OWNER).await?;
        let (_, headers, created) = harness.create(TENANT_A, github()).await?;
        let revision = etag(&headers)?;
        let stub = &harness.stub;
        match refused {
            "list" => stub.refuse_workflow_lists(429, "TooManyRequests").await,
            _ => stub.refuse_workflow_deletes(403, "Forbidden").await,
        }

        let (status, _, changed) = harness
            .call(
                TENANT_A,
                Method::PATCH,
                &path_of(&created),
                &[("If-Match", &revision)],
                Some(json!({"display_name": "Renamed"})),
            )
            .await?;

        assert_eq!(status, StatusCode::OK, "refused {refused}: {changed}");
        assert_eq!(
            changed["status"],
            json!({"state": "checking"}),
            "refused {refused}"
        );
        assert_eq!(
            stub.submitted().await.len(),
            2,
            "refused {refused}: the change still submits its run"
        );
    }
    Ok(())
}

#[test]
fn a_write_that_kubernetes_refuses_answers_500_and_logs_its_status() -> R {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut answers = Vec::new();
    let mut failure = None;
    let logs = insight_log_context::test_support::capture_output(|| {
        let flow = async {
            let harness = Harness::start(OWNER).await?;
            for (code, reason) in [(403, "Forbidden"), (422, "Invalid"), (500, "InternalError")] {
                harness.stub.refuse_secret_writes(code, reason).await;
                answers.push((code, harness.create(TENANT_A, github()).await?.0));
            }
            Ok::<_, Box<dyn std::error::Error>>(())
        };
        failure = runtime.block_on(flow).err().map(|error| error.to_string());
    });

    assert_eq!(failure, None);
    assert_eq!(
        answers,
        [
            (403, StatusCode::INTERNAL_SERVER_ERROR),
            (422, StatusCode::INTERNAL_SERVER_ERROR),
            (500, StatusCode::SERVICE_UNAVAILABLE),
        ]
    );
    for (code, reason) in [(403, "Forbidden"), (422, "Invalid"), (500, "InternalError")] {
        let logged = logs.lines().filter(|line| {
            line.contains(&format!("\"code\":{code}"))
                && line.contains(&format!("\"reason\":\"{reason}\""))
        });
        assert_eq!(logged.count(), 1, "should log {code} {reason} once: {logs}");
    }
    assert!(!logs.contains(TOKEN), "{logs}");
    Ok(())
}

#[tokio::test]
async fn an_instance_deleted_while_no_run_can_start_stays_deleted() -> R {
    let harness = Harness::start(OWNER).await?;
    let _busy = harness.state.schedule_slots.acquire_many(4).await?;
    let tenant = Tenant::parse(TENANT_A).ok_or("tenant")?;
    let (_, headers, created) = harness.create(TENANT_A, github()).await?;
    let revision = etag(&headers)?;
    let source_id = created["source_id"].as_str().ok_or("source_id")?;
    harness
        .stub
        .put_cron_workflow(json!({
            "apiVersion": "argoproj.io/v1alpha1", "kind": "CronWorkflow",
            "metadata": {
                "name": Instance::parse("github", source_id)?.workflow_name(tenant)?,
                "labels": {
                    "app.kubernetes.io/component": "connector-sync",
                    "insight.cyberfabric.com/tenant": TENANT_A.to_string(),
                    "insight.cyberfabric.com/connector": "github",
                    "insight.cyberfabric.com/source-id": source_id,
                    "insight.cyberfabric.com/secret-revision": created["revision"],
                    "insight.cyberfabric.com/managed-by": "connectors-api",
                }
            },
            "spec": {"schedules": ["0 5 * * *"]}
        }))
        .await;
    harness.configured.lock().map_err(|_| "ledger")?.push([
        "github".to_owned(),
        TENANT_A.to_string(),
        source_id.to_owned(),
    ]);
    let url = format!("/v1/connectors/github/{source_id}");

    let (deleted, _, _) = harness
        .call(
            TENANT_A,
            Method::DELETE,
            &url,
            &[("If-Match", &revision)],
            None,
        )
        .await?;
    let (_, _, listed) = harness
        .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
        .await?;
    let (again, _, _) = harness
        .call(
            TENANT_A,
            Method::DELETE,
            &url,
            &[("If-Match", &revision)],
            None,
        )
        .await?;

    assert_eq!(deleted, StatusCode::NO_CONTENT);
    assert!(harness.stub.workflows().await.is_empty());
    assert_eq!(listed, json!({"instances": []}));
    assert_eq!(again, StatusCode::NOT_FOUND);
    Ok(())
}

#[tokio::test]
async fn a_caller_without_the_admin_role_reaches_no_instance_route() -> R {
    let harness = Harness::start(OTHER).await?;
    let url = "/v1/connectors/github/github-example-org";

    for (method, url, body) in [
        (Method::GET, "/v1/connectors", None),
        (Method::POST, "/v1/connectors", Some(github())),
        (Method::GET, url, None),
        (Method::PATCH, url, Some(json!({}))),
        (Method::DELETE, url, None),
    ] {
        let (status, _, _) = harness
            .call(
                TENANT_A,
                method.clone(),
                url,
                &[("If-Match", "\"1\"")],
                body,
            )
            .await?;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {url}");
    }
    assert!(harness.stub.secrets().await.is_empty());
    Ok(())
}

#[tokio::test]
async fn an_admin_who_is_not_an_owner_reads_instances_and_writes_none() -> R {
    let mut harness = Harness::start(ADMIN).await?;
    let mut saved = github_secret("github-example-org");
    saved["metadata"]["annotations"]["insight.cyberfabric.com/display-name"] = json!("Example Org");
    harness.stub.put_secret(saved).await;
    let before = harness.stub.secrets().await;
    let url = "/v1/connectors/github/github-example-org";
    let revision = ("If-Match", "\"1\"");
    let patch = ("Content-Type", MERGE_PATCH);

    for (case, method, url, headers, body) in [
        (
            "a create with a name in use",
            Method::POST,
            "/v1/connectors",
            vec![],
            Some(github()),
        ),
        (
            "a create that names a source id",
            Method::POST,
            "/v1/connectors",
            vec![],
            Some(json!({"connector": "github", "source_id": "x", "display_name": "New"})),
        ),
        (
            "a create with no field",
            Method::POST,
            "/v1/connectors",
            vec![],
            Some(json!({})),
        ),
        (
            "a create with no body",
            Method::POST,
            "/v1/connectors",
            vec![],
            None,
        ),
        (
            "a valid update",
            Method::PATCH,
            url,
            vec![revision, patch],
            Some(json!({"display_name": "New"})),
        ),
        (
            "an update with no revision",
            Method::PATCH,
            url,
            vec![],
            Some(json!({})),
        ),
        (
            "an update of an unknown connector",
            Method::PATCH,
            "/v1/connectors/unknown/x",
            vec![revision, patch],
            Some(json!({})),
        ),
        ("a valid delete", Method::DELETE, url, vec![revision], None),
        (
            "a delete with no revision",
            Method::DELETE,
            url,
            vec![],
            None,
        ),
    ] {
        let (status, _, answer) = harness.call(TENANT_A, method, url, &headers, body).await?;

        assert_eq!(status, StatusCode::FORBIDDEN, "{case}: {answer}");
        assert_eq!(answer["context"]["reason"], "owner_role_required", "{case}");
        assert_eq!(
            answer["detail"], "Only an owner can add, change or remove a connector.",
            "{case}"
        );
    }
    let (listed, _, _) = harness
        .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
        .await?;
    let (read, _, _) = harness.call(TENANT_A, Method::GET, url, &[], None).await?;

    assert_eq!(listed, StatusCode::OK);
    assert_eq!(read, StatusCode::OK);
    assert_eq!(harness.stub.secrets().await, before);
    assert!(drain(&mut harness.records).is_empty());
    Ok(())
}

#[test]
fn a_write_refused_to_a_caller_who_is_not_an_owner_logs_one_warning() -> R {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut failure = None;
    let logs = insight_log_context::test_support::capture_output(|| {
        let flow = async {
            let harness = Harness::start(ADMIN).await?;
            harness.create(TENANT_A, github()).await?;
            Ok::<_, Box<dyn std::error::Error>>(())
        };
        failure = runtime.block_on(flow).err().map(|error| error.to_string());
    });

    assert_eq!(failure, None);
    let denials: Vec<&str> = logs
        .lines()
        .filter(|line| line.contains("owner check denied"))
        .collect();
    assert_eq!(denials.len(), 1, "{logs}");
    assert!(denials[0].contains("\"level\":\"WARN\""), "{logs}");
    assert!(denials[0].contains("\"caller\":\""), "{logs}");
    assert!(!logs.contains(TOKEN), "{logs}");
    Ok(())
}

#[tokio::test]
async fn without_a_secret_store_a_valid_form_answers_503_and_an_invalid_one_400() -> R {
    let mut harness = Harness::start(OWNER).await?;
    harness.store = None;

    let (valid, _, _) = harness.create(TENANT_A, github()).await?;
    let (invalid, _, _) = harness
        .create(
            TENANT_A,
            json!({"connector": "gitlab", "display_name": "Example"}),
        )
        .await?;
    let (listed, _, _) = harness
        .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
        .await?;

    assert_eq!(valid, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(invalid, StatusCode::BAD_REQUEST);
    assert_eq!(listed, StatusCode::SERVICE_UNAVAILABLE);
    Ok(())
}

#[test]
fn a_failed_or_over_limit_argo_list_still_lists_the_instances_and_warns() -> R {
    let cases = [
        ("cronworkflows", "CronWorkflow", "connector-sync", false),
        ("workflows", "Workflow", "connector-reconcile", false),
        ("cronworkflows", "CronWorkflow", "connector-sync", true),
        ("workflows", "Workflow", "connector-reconcile", true),
    ];
    for (resource, list, component, over_limit) in cases {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let mut listed = None;
        let mut failure = None;
        let logs = insight_log_context::test_support::capture_output(|| {
            let flow = async {
                let harness = Harness::start(OWNER).await?;
                harness.create(TENANT_A, github()).await?;
                if over_limit {
                    for object in 0..=1000 {
                        let object = json!({"metadata": {
                            "name": format!("example-{object}"),
                            "labels": {
                                "app.kubernetes.io/component": component,
                                "insight.cyberfabric.com/tenant": TENANT_A.to_string(),
                            }
                        }});
                        if resource == "workflows" {
                            harness.stub.put_workflow(object).await;
                        } else {
                            harness.stub.put_cron_workflow(object).await;
                        }
                    }
                } else {
                    harness.stub.refuse_list(resource).await;
                }
                listed = Some(
                    harness
                        .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
                        .await?,
                );
                Ok::<_, Box<dyn std::error::Error>>(())
            };
            failure = runtime.block_on(flow).err().map(|error| error.to_string());
        });

        let case = format!("{resource}, over limit: {over_limit}");
        assert_eq!(failure, None, "{case}");
        let (status, _, body) = listed.ok_or("no answer")?;
        assert_eq!(status, StatusCode::OK, "{case}: {body}");
        assert_eq!(
            body["instances"].as_array().map(Vec::len),
            Some(1),
            "{case}: {body}"
        );
        let warned = logs
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .any(|line| {
                line["level"] == "WARN"
                    && line["fields"]["list"] == list
                    && line["fields"]["tenant"] == TENANT_A.to_string()
            });
        assert!(
            warned,
            "{case}: one WARN must name the list and the tenant: {logs}"
        );
    }
    Ok(())
}

#[test]
fn no_answer_and_no_log_line_carries_a_secret_value() -> R {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut answers = Vec::new();
    let mut failure = None;
    let logs = insight_log_context::test_support::capture_output(|| {
        let flow = async {
            let harness = Harness::start(OWNER).await?;
            harness.stub.refuse_workflows().await;
            let (_, headers, created) = harness.create(TENANT_A, github()).await?;
            let url = &path_of(&created);
            answers.push(created);
            let revision = etag(&headers)?;
            let mut refused = github();
            refused["fields"]["github_start_date"] = json!(TOKEN);
            refused["fields"]["github_organizations"] = json!(TOKEN);
            answers.push(harness.create(TENANT_A, refused).await?.2);
            let patch =
                json!({"fields": {"github_token": NEW_TOKEN, "github_start_date": NEW_TOKEN}});
            answers.push(
                harness
                    .call(
                        TENANT_A,
                        Method::PATCH,
                        url,
                        &[("If-Match", &revision)],
                        Some(patch),
                    )
                    .await?
                    .2,
            );
            let patch = json!({"fields": {"github_token": NEW_TOKEN}});
            let (_, headers, changed) = harness
                .call(
                    TENANT_A,
                    Method::PATCH,
                    url,
                    &[("If-Match", &revision)],
                    Some(patch),
                )
                .await?;
            answers.push(changed);
            answers.push(
                harness
                    .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
                    .await?
                    .2,
            );
            let revision = etag(&headers)?;
            answers.push(
                harness
                    .call(
                        TENANT_A,
                        Method::DELETE,
                        url,
                        &[("If-Match", &revision)],
                        None,
                    )
                    .await?
                    .2,
            );
            Ok::<_, Box<dyn std::error::Error>>(())
        };
        failure = runtime.block_on(flow).err().map(|error| error.to_string());
    });

    assert_eq!(failure, None);
    assert_eq!(answers.len(), 6);
    assert!(
        logs.contains("Reconcile run"),
        "the refused submit must be logged: {logs}"
    );
    for secret in [TOKEN, NEW_TOKEN] {
        for answer in &answers {
            assert!(!answer.to_string().contains(secret), "{answer}");
        }
        assert!(!logs.contains(secret), "{logs}");
    }
    Ok(())
}

#[tokio::test]
async fn a_body_that_is_not_a_json_object_is_refused() -> R {
    let harness = Harness::start(OWNER).await?;
    let (_, headers, created) = harness.create(TENANT_A, github()).await?;
    let revision = etag(&headers)?;
    let positional = json!(["github", "positional", "Positional", {
        "github_token": TOKEN,
        "github_organizations": ["example-org"],
        "github_start_date": "2026-01-15",
    }]);

    let (posted, _, _) = harness.create(TENANT_A, positional).await?;
    let (patched, _, _) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            &path_of(&created),
            &[("If-Match", &revision)],
            Some(json!(["Renamed"])),
        )
        .await?;

    assert_eq!(posted, StatusCode::BAD_REQUEST);
    assert_eq!(patched, StatusCode::BAD_REQUEST);
    let secrets = harness.stub.secrets().await;
    assert_eq!(secrets.len(), 1);
    assert_eq!(
        secrets[0]["metadata"]["resourceVersion"],
        created["revision"]
    );
    Ok(())
}

#[tokio::test]
async fn a_body_with_a_key_the_operation_does_not_have_is_refused() -> R {
    let harness = Harness::start(OWNER).await?;
    let (_, headers, created) = harness.create(TENANT_A, github()).await?;
    let revision = etag(&headers)?;
    let path = path_of(&created);
    let url = path.as_str();
    let mut with_source_id = github();
    with_source_id["source_id"] = json!("github-chosen");
    let mut with_tenant = github();
    with_tenant["tenant"] = json!(TENANT_B.to_string());

    for (method, url, body) in [
        (Method::POST, "/v1/connectors", with_source_id),
        (Method::POST, "/v1/connectors", with_tenant),
        (
            Method::PATCH,
            url,
            json!({"display_name": "Renamed", "source_id": "renamed"}),
        ),
        (Method::PATCH, url, json!({"connector": "jira"})),
    ] {
        let (status, _, answer) = harness
            .call(
                TENANT_A,
                method.clone(),
                url,
                &[("If-Match", &revision)],
                Some(body.clone()),
            )
            .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {body}: {answer}");
        assert_eq!(violations(&answer), ["body"], "{method} {body}");
    }
    let secrets = harness.stub.secrets().await;
    assert_eq!(secrets.len(), 1);
    assert_eq!(
        secrets[0]["metadata"]["resourceVersion"],
        created["revision"]
    );
    Ok(())
}

#[tokio::test]
async fn a_change_is_accepted_only_as_a_json_merge_patch() -> R {
    let harness = Harness::start(OWNER).await?;
    let (_, headers, created) = harness.create(TENANT_A, github()).await?;
    let url = &path_of(&created);
    let mut revision = etag(&headers)?;

    for (media, expected) in [
        ("application/json", StatusCode::UNSUPPORTED_MEDIA_TYPE),
        ("text/plain", StatusCode::UNSUPPORTED_MEDIA_TYPE),
        ("application/merge-patch+json", StatusCode::OK),
        (
            "Application/Merge-Patch+JSON; charset=utf-8",
            StatusCode::OK,
        ),
    ] {
        let (status, headers, body) = harness
            .call(
                TENANT_A,
                Method::PATCH,
                url,
                &[("If-Match", &revision), ("Content-Type", media)],
                Some(json!({"display_name": format!("Renamed as {media}")})),
            )
            .await?;
        assert_eq!(status, expected, "{media}: {body}");
        if status == StatusCode::OK {
            revision = etag(&headers)?;
        }
    }
    assert_eq!(harness.stub.submitted().await.len(), 3);
    Ok(())
}

#[tokio::test]
async fn a_merge_patch_cannot_clear_a_required_value_or_name_an_unknown_key() -> R {
    let harness = Harness::start(OWNER).await?;
    let (_, headers, created) = harness.create(TENANT_A, github()).await?;
    let url = &path_of(&created);
    let revision = etag(&headers)?;

    for (patch, expected) in [
        (json!({"display_name": null}), "display_name"),
        (json!({"display_name": "  "}), "display_name"),
        (json!({"fields": {"no_such_key": null}}), "no_such_key"),
        (json!({"fields": {"github_token": null}}), "github_token"),
        (json!({"fields": {"github_token": " \t "}}), "github_token"),
        (
            json!({"fields": {"github_start_date": "   "}}),
            "github_start_date",
        ),
    ] {
        let (status, _, body) = harness
            .call(
                TENANT_A,
                Method::PATCH,
                url,
                &[("If-Match", &revision)],
                Some(patch.clone()),
            )
            .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{patch}: {body}");
        assert_eq!(violations(&body), [expected], "{patch}");
    }
    let secrets = harness.stub.secrets().await;
    assert_eq!(
        secrets[0]["metadata"]["resourceVersion"],
        created["revision"]
    );
    Ok(())
}

#[tokio::test]
async fn a_value_that_one_secret_cannot_store_is_refused_before_the_write() -> R {
    let harness = Harness::start(OWNER).await?;
    let mut long_token = github();
    long_token["fields"]["github_token"] = json!("x".repeat(1_500_000));
    let mut many_organizations = github();
    let organizations: Vec<String> = (0..50_000).map(|index| format!("org-{index}")).collect();
    many_organizations["fields"]["github_organizations"] = json!(organizations);

    for (body, field) in [
        (long_token, "github_token"),
        (many_organizations, "github_organizations"),
    ] {
        let (status, _, answer) = harness.create(TENANT_A, body).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {answer}");
        assert_eq!(violations(&answer), [field]);
    }
    assert!(harness.stub.secrets().await.is_empty());
    Ok(())
}

#[tokio::test]
async fn each_instance_write_emits_one_event_with_keys_and_no_secret_value() -> R {
    let mut harness = Harness::start(OWNER).await?;

    let (_, headers, created) = harness.create(TENANT_A, github()).await?;
    let source_id = created["source_id"].as_str().ok_or("source_id")?;
    let url = &path_of(&created);
    let patch = json!({"display_name": "Renamed", "fields": {"github_token": NEW_TOKEN}});
    let (_, headers, changed) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            url,
            &[("If-Match", &etag(&headers)?)],
            Some(patch),
        )
        .await?;
    let (deleted, _, _) = harness
        .call(
            TENANT_A,
            Method::DELETE,
            url,
            &[("If-Match", &etag(&headers)?)],
            None,
        )
        .await?;
    assert_eq!(deleted, StatusCode::NO_CONTENT);

    let records = drain(&mut harness.records);
    for record in &records {
        let payload = String::from_utf8_lossy(&record.payload);
        for secret in [TOKEN, NEW_TOKEN] {
            assert!(!payload.contains(secret), "{payload}");
        }
    }
    let events = records
        .iter()
        .map(Record::envelope)
        .collect::<Result<Vec<_>, _>>()?;
    let expected = [
        (
            Action::ConnectorInstanceCreated,
            json!({
                "revision": created["revision"],
                "fields": ["github_organizations", "github_start_date", "github_token"],
            }),
        ),
        (
            Action::ConnectorInstanceUpdated,
            json!({
                "revision": changed["revision"],
                "renamed": true,
                "fields": ["github_token"],
            }),
        ),
        (Action::ConnectorInstanceDeleted, json!({})),
    ];
    assert_eq!(events.len(), expected.len(), "{events:?}");
    for (event, (action, details)) in events.iter().zip(expected) {
        assert_eq!(event.action, action);
        assert_eq!(event.details, details, "{action:?}");
        assert_eq!(event.tenant_id.as_uuid(), TENANT_A, "{action:?}");
        assert_eq!(event.actor.id, PERSON.to_string(), "{action:?}");
        assert_eq!(event.category, Category::Admin);
        assert_eq!(event.outcome, Outcome::Success);
        assert_eq!(event.service, "connectors");
        assert_eq!(event.target.target_type, "connector_instance");
        assert_eq!(event.target.id, format!("github/{source_id}"));
    }
    Ok(())
}

#[test]
fn a_create_logs_one_audit_line_with_the_field_keys_and_no_secret_value() -> R {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut failure = None;
    let mut created = Value::Null;
    let logs = insight_log_context::test_support::capture_output(|| {
        let flow = async {
            let harness = Harness::start(OWNER).await?;
            let (status, _, body) = harness.create(TENANT_A, github()).await?;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            created = body;
            Ok::<_, Box<dyn std::error::Error>>(())
        };
        failure = runtime.block_on(flow).err().map(|error| error.to_string());
    });

    assert_eq!(failure, None);
    let lines: Vec<Value> = logs
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .filter(|line: &Value| line["target"] == "audit")
        .collect();
    assert_eq!(lines.len(), 1, "{logs}");
    let fields = &lines[0]["fields"];
    assert_eq!(fields["event"], "connector_instance_created");
    assert_eq!(fields["tenant_id"], TENANT_A.to_string());
    assert_eq!(fields["person_id"], PERSON.to_string());
    assert_eq!(fields["target_type"], "connector_instance");
    let source_id = created["source_id"].as_str().ok_or("source_id")?;
    assert_eq!(fields["target_id"], format!("github/{source_id}"));
    assert_eq!(
        fields["fields"],
        r#"["github_organizations", "github_start_date", "github_token"]"#
    );
    assert!(!logs.contains(TOKEN), "{logs}");
    Ok(())
}

#[tokio::test]
async fn a_change_of_the_fields_alone_is_audited_as_not_renamed() -> R {
    let mut harness = Harness::start(OWNER).await?;
    let (_, headers, created) = harness.create(TENANT_A, github()).await?;
    drain(&mut harness.records);

    let (status, _, changed) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            &path_of(&created),
            &[("If-Match", &etag(&headers)?)],
            Some(json!({"fields": {"github_token": NEW_TOKEN}})),
        )
        .await?;

    assert_eq!(status, StatusCode::OK, "{changed}");
    let events = events(&mut harness.records)?;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(
        events[0].details,
        json!({"revision": changed["revision"], "renamed": false, "fields": ["github_token"]})
    );
    Ok(())
}

#[tokio::test]
async fn a_change_that_changes_nothing_writes_runs_and_audits_nothing() -> R {
    let mut harness = Harness::start(OWNER).await?;
    let (_, headers, created) = harness.create(TENANT_A, github()).await?;
    let url = &path_of(&created);
    let revision = etag(&headers)?;
    drain(&mut harness.records);
    let stored_before = harness.stub.secrets().await;

    let sent_back = json!({"display_name": created["display_name"], "fields": github()["fields"]});
    for patch in [json!({}), sent_back] {
        let (status, headers, body) = harness
            .call(
                TENANT_A,
                Method::PATCH,
                url,
                &[("If-Match", &revision)],
                Some(patch.clone()),
            )
            .await?;
        assert_eq!(status, StatusCode::OK, "{patch}: {body}");
        assert_eq!(etag(&headers)?, revision, "{patch}");
    }

    let (stale, _, body) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            url,
            &[("If-Match", "\"999\"")],
            Some(json!({})),
        )
        .await?;
    assert_eq!(stale, StatusCode::PRECONDITION_FAILED, "{body}");

    assert_eq!(
        harness.stub.secrets().await,
        stored_before,
        "no Secret write"
    );
    assert_eq!(
        harness.stub.submitted().await.len(),
        1,
        "only the run of the create"
    );
    assert!(events(&mut harness.records)?.is_empty(), "no audit event");

    let renamed = json!({"display_name": "Renamed"});
    let (status, _, body) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            url,
            &[("If-Match", &revision)],
            Some(renamed),
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_ne!(
        harness.stub.secrets().await,
        stored_before,
        "a real change writes"
    );
    assert_eq!(
        harness.stub.submitted().await.len(),
        2,
        "a real change starts a run"
    );
    assert_eq!(
        events(&mut harness.records)?.len(),
        1,
        "a real change is audited"
    );
    Ok(())
}

#[tokio::test]
async fn a_change_that_changes_nothing_answers_412_after_a_concurrent_write() -> R {
    let harness = Harness::start(OWNER).await?;
    let (_, headers, created) = harness.create(TENANT_A, github()).await?;
    let revision = etag(&headers)?;
    let mut renamed = harness.stub.secrets().await[0].clone();
    renamed["metadata"]["annotations"]["insight.cyberfabric.com/display-name"] = json!("Renamed");
    harness.stub.put_secret_after_next_list(renamed).await;

    let (status, _, body) = harness
        .call(
            TENANT_A,
            Method::PATCH,
            &path_of(&created),
            &[("If-Match", &revision)],
            Some(json!({})),
        )
        .await?;

    assert_eq!(status, StatusCode::PRECONDITION_FAILED, "{body}");
    Ok(())
}

#[tokio::test]
async fn the_run_after_each_write_selects_the_instance_by_the_tenant_of_the_caller() -> R {
    let harness = Harness::start(OWNER).await?;
    harness.create(TENANT_A, github()).await?;

    let (_, headers, created) = harness.create(TENANT_B, github()).await?;
    let url = &path_of(&created);
    let (_, headers, _) = harness
        .call(
            TENANT_B,
            Method::PATCH,
            url,
            &[("If-Match", &etag(&headers)?)],
            Some(json!({"display_name": "Renamed"})),
        )
        .await?;
    harness
        .call(
            TENANT_B,
            Method::DELETE,
            url,
            &[("If-Match", &etag(&headers)?)],
            None,
        )
        .await?;

    let runs = harness.stub.submitted().await;
    assert_eq!(runs.len(), 4, "one run for each write");
    assert_eq!(
        harness.stub.workflows().await.len(),
        2,
        "a write replaces only the earlier run of its own instance"
    );
    for run in &runs[1..] {
        let parameters = &run["spec"]["arguments"]["parameters"];
        assert_eq!(
            run["metadata"]["labels"]["insight.cyberfabric.com/tenant"],
            TENANT_B.to_string(),
            "{run}"
        );
        assert_eq!(
            parameters[0],
            json!({"name": "tenant", "value": TENANT_B.to_string()})
        );
    }
    assert_eq!(
        harness.stub.secrets().await.len(),
        1,
        "the instance of tenant A stays"
    );
    Ok(())
}

#[tokio::test]
async fn a_refused_instance_write_emits_no_event() -> R {
    let mut harness = Harness::start(OWNER).await?;
    let (_, headers, created) = harness.create(TENANT_A, github()).await?;
    let path = path_of(&created);
    let url = path.as_str();
    let revision = etag(&headers)?;
    drain(&mut harness.records);
    let token = json!({"fields": {"github_token": NEW_TOKEN}});
    let mut invalid_form = github();
    invalid_form["fields"]["github_start_date"] = json!("15.01.2026");

    let refused = [
        (
            TENANT_A,
            Method::POST,
            "/v1/connectors",
            None,
            Some(invalid_form),
        ),
        (TENANT_A, Method::PATCH, url, None, Some(token.clone())),
        (
            TENANT_A,
            Method::PATCH,
            url,
            Some("\"999\""),
            Some(token.clone()),
        ),
        (
            TENANT_A,
            Method::PATCH,
            url,
            Some(revision.as_str()),
            Some(json!({"display_name": " "})),
        ),
        (TENANT_A, Method::DELETE, url, Some("\"999\""), None),
        (
            TENANT_B,
            Method::PATCH,
            url,
            Some(revision.as_str()),
            Some(token),
        ),
        (TENANT_B, Method::DELETE, url, Some(revision.as_str()), None),
    ];
    for (tenant, method, url, if_match, body) in refused {
        let headers: Vec<_> = if_match.map(|tag| ("If-Match", tag)).into_iter().collect();
        let (status, _, answer) = harness
            .call(tenant, method.clone(), url, &headers, body)
            .await?;
        assert!(
            status.is_client_error(),
            "{method} {url}: {status} {answer}"
        );
    }

    let after_refusals = events(&mut harness.records)?;
    assert!(after_refusals.is_empty(), "{after_refusals:?}");
    let (status, _, _) = harness
        .call(
            TENANT_A,
            Method::DELETE,
            url,
            &[("If-Match", &revision)],
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let deleted: Vec<_> = events(&mut harness.records)?
        .iter()
        .map(|event| event.action)
        .collect();
    assert_eq!(deleted, [Action::ConnectorInstanceDeleted]);
    Ok(())
}

fn zoom_secret(saved_at: chrono::DateTime<chrono::Utc>) -> Value {
    json!({
        "apiVersion": "v1", "kind": "Secret",
        "metadata": {
            "name": "insight-zoom-main",
            "labels": {
                "app.kubernetes.io/part-of": "insight",
                "insight.cyberfabric.com/tenant": TENANT_A.to_string()
            },
            "annotations": {
                "insight.cyberfabric.com/connector": "zoom",
                "insight.cyberfabric.com/source-id": "main",
                "insight.cyberfabric.com/updated-at": saved_at.to_rfc3339()
            }
        },
        "data": {}
    })
}

async fn health_statuses(
    harness: &Harness,
) -> Result<BTreeMap<String, Value>, Box<dyn std::error::Error>> {
    if let Ok(mut configured) = harness.configured.lock() {
        for connector in ["zoom", "zoom-joined"] {
            configured.push([connector, &TENANT_A.to_string(), "main"].map(str::to_owned));
        }
    }
    let (status, _, health) = harness
        .call(TENANT_A, Method::GET, "/v1/connector-health", &[], None)
        .await?;
    assert_eq!(status, StatusCode::OK, "{health}");
    Ok(health["connectors"]
        .as_array()
        .ok_or("connectors")?
        .iter()
        .filter_map(|row| {
            let connector = row["connector"].as_str()?.to_owned();
            Some((connector, row["status"].clone()))
        })
        .collect())
}

#[tokio::test]
async fn a_bundled_connector_shows_its_own_pause_and_not_the_pause_of_its_main() -> R {
    let admin = json!({"state": "paused", "cause": "admin"});
    let working = json!({"state": "working"});
    for (paused, zoom, zoom_joined) in [
        ("zoom-joined", &working, &admin),
        ("zoom", &admin, &working),
    ] {
        let pauses = vec![
            pause_of(Some((paused, "main")), true, false),
            pause(None, false, false),
        ];
        let harness = Harness::with_pauses(OWNER, pauses).await?;

        let shown = health_statuses(&harness).await?;

        assert_eq!(
            shown.get("zoom"),
            Some(zoom),
            "pause on {paused}: {shown:?}"
        );
        assert_eq!(
            shown.get("zoom-joined"),
            Some(zoom_joined),
            "pause on {paused}: {shown:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_bundled_connector_checks_while_the_check_of_its_main_waits() -> R {
    let harness = Harness::start(OWNER).await?;
    harness
        .stub
        .put_secret(zoom_secret(chrono::Utc::now()))
        .await;

    let shown = health_statuses(&harness).await?;

    assert_eq!(
        shown.get("zoom-joined"),
        Some(&json!({"state": "checking"})),
        "{shown:?}"
    );
    Ok(())
}

mod status;
