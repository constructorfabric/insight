use std::sync::Arc;

use axum::body::{Body, Bytes, to_bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::{Extension, Json, Router};
use serde_json::{Value, json};
use toolkit::api::OpenApiRegistryImpl;
use toolkit_security::SecurityContext;
use tower::ServiceExt;
use uuid::Uuid;

use super::Store;
use crate::api::AppState;
use crate::domain::connector_catalog::{ConnectorCatalog, load};
use crate::domain::connector_schedules::{Instance, Tenant};
use crate::infra::instance_stub::InstanceStub;

type R = Result<(), Box<dyn std::error::Error>>;
type Answer = (StatusCode, HeaderMap, Value);

const ADMIN_ROLE: &str = "a4d11000-0000-4000-8000-000000000001";
const OTHER_ROLE: &str = "00000000-0000-4000-8000-000000000001";
const TOKEN: &str = "example-github-token-6f1d";
const NEW_TOKEN: &str = "example-github-token-9a2c";
const TENANT_A: Uuid = Uuid::from_u128(0x0a);
const TENANT_B: Uuid = Uuid::from_u128(0x0b);
const MERGE_PATCH: &str = "application/merge-patch+json";
const ABSENT_LEDGER: &str =
    "Code: 60. DB::Exception: Table ingestion_history.sync_events does not exist. (UNKNOWN_TABLE)";
// WORKAROUND: the host that `clickhouse::test::Mock` hands out. The client then speaks RowBinary
// without a header, so the ledger stub can write the rows.
const MOCKED_CLICKHOUSE: &str = "http://mocked.clickhouse.test";

type Configured = Arc<std::sync::Mutex<Vec<[String; 3]>>>;

struct Harness {
    stub: InstanceStub,
    configured: Configured,
    state: Arc<AppState>,
    catalog: Arc<ConnectorCatalog>,
    store: Store,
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
    async fn start(role: &'static str) -> Result<Self, Box<dyn std::error::Error>> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", listener.local_addr()?);
        let upstream = Router::new().route(
            "/v1/me",
            get(move || async move { Json(json!({"roles": [{"role_id": role}]})) }),
        );
        let upstream = tokio::spawn(async move {
            let _ = axum::serve(listener, upstream).await;
        });
        let configured = Configured::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let ledger_url = format!("{MOCKED_CLICKHOUSE}:{}", listener.local_addr()?.port());
        let ledger = Router::new()
            .fallback(any(ledger))
            .with_state(Arc::clone(&configured));
        let ledger = tokio::spawn(async move {
            let _ = axum::serve(listener, ledger).await;
        });
        let stub = InstanceStub::start().await?;
        let state = Arc::new(AppState {
            db: sea_orm::MockDatabase::new(sea_orm::DatabaseBackend::MySql).into_connection(),
            ch: insight_clickhouse::Client::new(insight_clickhouse::Config::new(
                &ledger_url,
                "default",
            )),
            identity: crate::infra::identity::IdentityClient::new(&url)?,
            cluster: stub.cluster(),
            schedule_slots: tokio::sync::Semaphore::new(4),
            ingestion_read_slots: tokio::sync::Semaphore::new(4),
            audit: insight_audit::Emitter::disabled("connectors"),
        });
        let store: Store = Some(Arc::new(stub.store()));
        Ok(Self {
            stub,
            configured,
            state,
            catalog: Arc::new(load(false)?),
            store,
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
        let ctx = SecurityContext::builder()
            .subject_id(Uuid::from_u128(0x5eed))
            .subject_tenant_id(tenant)
            .build()?;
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

async fn ledger(State(configured): State<Configured>, sql: Bytes) -> Response {
    let instances = configured
        .lock()
        .map(|instances| instances.clone())
        .unwrap_or_default();
    if instances.is_empty() {
        return (StatusCode::NOT_FOUND, ABSENT_LEDGER).into_response();
    }
    let sql = String::from_utf8_lossy(&sql);
    let mut rows = Vec::new();
    if sql.contains("AS sealed_at") {
        put_string(&mut rows, "example-tick");
        rows.extend_from_slice(&0_i64.to_le_bytes());
    } else if sql.contains("AS interval_ms") {
        rows.extend_from_slice(&[0; 16]);
    } else if sql.contains("schedule_suspended") {
        for instance in &instances {
            for column in instance {
                put_string(&mut rows, column);
            }
            rows.push(0);
            put_string(&mut rows, "");
            put_string(&mut rows, "");
            rows.push(0);
        }
    }
    rows.into_response()
}

fn github(source_id: Option<&str>) -> Value {
    let mut body = json!({
        "connector": "github",
        "display_name": "Example Org",
        "fields": {
            "github_token": TOKEN,
            "github_organizations": ["example-org"],
            "github_start_date": "2026-01-15",
        }
    });
    if let Some(source_id) = source_id {
        body["source_id"] = json!(source_id);
    }
    body
}

fn etag(headers: &HeaderMap) -> Result<String, Box<dyn std::error::Error>> {
    Ok(headers
        .get(header::ETAG)
        .ok_or("missing ETag")?
        .to_str()?
        .to_owned())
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
async fn an_admin_adds_changes_and_deletes_an_instance() -> R {
    let harness = Harness::start(ADMIN_ROLE).await?;

    let (status, headers, created) = harness.create(TENANT_A, github(None)).await?;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["source_id"], "github-example-org");
    assert_eq!(created["state"], "pending");
    assert_eq!(created["secret_fields"]["github_token"]["set"], true);
    let first = etag(&headers)?;
    assert_eq!(
        first,
        format!("\"{}\"", created["revision"].as_str().ok_or("revision")?)
    );

    let url = "/v1/connectors/github/github-example-org";
    let (status, _, listed) = harness
        .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
        .await?;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["instances"][0]["source_id"], "github-example-org");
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
    assert_eq!(changed["state"], "pending");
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
    let runs: Vec<Value> = harness.stub.workflows().await;
    assert_eq!(runs.len(), 3, "one reconcile run after each write");
    Ok(())
}

#[tokio::test]
async fn an_admin_of_another_tenant_cannot_reach_the_instance() -> R {
    let harness = Harness::start(ADMIN_ROLE).await?;
    let (_, headers, created) = harness.create(TENANT_A, github(None)).await?;
    let revision = etag(&headers)?;
    let url = "/v1/connectors/github/github-example-org";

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
    let harness = Harness::start(ADMIN_ROLE).await?;
    harness.create(TENANT_A, github(None)).await?;
    let url = "/v1/connectors/github/github-example-org";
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
async fn a_source_id_in_use_answers_409() -> R {
    let harness = Harness::start(ADMIN_ROLE).await?;
    harness.create(TENANT_A, github(Some("shared"))).await?;
    let jira = json!({
        "connector": "jira",
        "source_id": "shared",
        "display_name": "Example Jira",
        "fields": {
            "jira_instance_url": "https://example.atlassian.net",
            "jira_email": "user@example.com",
            "jira_api_token": "example-jira-token",
        }
    });

    let (status, _, body) = harness.create(TENANT_A, jira.clone()).await?;
    let (other_tenant, _, _) = harness.create(TENANT_B, jira).await?;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(other_tenant, StatusCode::CREATED);
    Ok(())
}

#[tokio::test]
async fn an_operator_instance_is_listed_read_only_and_refuses_a_change() -> R {
    let harness = Harness::start(ADMIN_ROLE).await?;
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
async fn a_tenant_with_20_instances_cannot_add_another() -> R {
    let harness = Harness::start(ADMIN_ROLE).await?;
    for index in 0..20 {
        let (status, _, body) = harness
            .create(TENANT_A, github(Some(&format!("github-{index}"))))
            .await?;
        assert_eq!(status, StatusCode::CREATED, "{index}: {body}");
    }

    let (status, _, body) = harness.create(TENANT_A, github(Some("github-20"))).await?;
    let (other_tenant, _, _) = harness.create(TENANT_B, github(Some("github-20"))).await?;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(other_tenant, StatusCode::CREATED);
    Ok(())
}

#[tokio::test]
async fn a_form_with_problems_names_each_field_and_writes_nothing() -> R {
    let harness = Harness::start(ADMIN_ROLE).await?;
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
                "source_id": "Not_A_Label",
                "fields": {
                    "github_organizations": "example-org",
                    "github_start_date": "15.01.2026",
                    "insight_tenant_id": TENANT_B.to_string(),
                }
            }),
            vec![
                "display_name",
                "source_id",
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
    assert!(harness.stub.workflows().await.is_empty());
    Ok(())
}

#[tokio::test]
async fn an_instance_whose_sync_cron_workflow_carries_its_revision_is_configured_without_a_result()
-> R {
    let harness = Harness::start(ADMIN_ROLE).await?;
    let tenant = Tenant::parse(TENANT_A).ok_or("tenant")?;
    for (source_id, applied) in [("current", None), ("older", Some("0"))] {
        let (status, _, created) = harness.create(TENANT_A, github(Some(source_id))).await?;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let revision = created["revision"].as_str().ok_or("revision")?;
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
    }

    let (status, _, listed) = harness
        .call(TENANT_A, Method::GET, "/v1/connectors", &[], None)
        .await?;

    assert_eq!(status, StatusCode::OK, "{listed}");
    let state_of = |source_id: &str| {
        listed["instances"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["source_id"] == source_id))
            .map(|row| row["state"].clone())
    };
    assert_eq!(state_of("current"), Some(json!("configured")), "{listed}");
    assert_eq!(state_of("older"), Some(json!("pending")), "{listed}");
    Ok(())
}

#[tokio::test]
async fn a_failed_run_submit_still_saves_the_instance_as_pending() -> R {
    let harness = Harness::start(ADMIN_ROLE).await?;
    harness.stub.refuse_workflows().await;

    let (status, _, created) = harness.create(TENANT_A, github(None)).await?;

    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["state"], "pending");
    assert_eq!(harness.stub.secrets().await.len(), 1);
    Ok(())
}

#[tokio::test]
async fn an_instance_deleted_while_no_run_can_start_stays_deleted() -> R {
    let harness = Harness::start(ADMIN_ROLE).await?;
    let _busy = harness.state.schedule_slots.acquire_many(4).await?;
    let tenant = Tenant::parse(TENANT_A).ok_or("tenant")?;
    let (_, headers, created) = harness.create(TENANT_A, github(None)).await?;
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
    let harness = Harness::start(OTHER_ROLE).await?;
    let url = "/v1/connectors/github/github-example-org";

    for (method, url, body) in [
        (Method::GET, "/v1/connectors", None),
        (Method::POST, "/v1/connectors", Some(github(None))),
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
async fn without_a_secret_store_a_valid_form_answers_503_and_an_invalid_one_400() -> R {
    let mut harness = Harness::start(ADMIN_ROLE).await?;
    harness.store = None;

    let (valid, _, _) = harness.create(TENANT_A, github(None)).await?;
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
                let harness = Harness::start(ADMIN_ROLE).await?;
                harness.create(TENANT_A, github(None)).await?;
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
            body["instances"][0]["source_id"], "github-example-org",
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
            let harness = Harness::start(ADMIN_ROLE).await?;
            harness.stub.refuse_workflows().await;
            let url = "/v1/connectors/github/github-example-org";
            let (_, headers, created) = harness.create(TENANT_A, github(None)).await?;
            answers.push(created);
            let revision = etag(&headers)?;
            let mut refused = github(None);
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
    let harness = Harness::start(ADMIN_ROLE).await?;
    let (_, headers, created) = harness.create(TENANT_A, github(None)).await?;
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
            "/v1/connectors/github/github-example-org",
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
async fn a_change_is_accepted_only_as_a_json_merge_patch() -> R {
    let harness = Harness::start(ADMIN_ROLE).await?;
    let (_, headers, _) = harness.create(TENANT_A, github(None)).await?;
    let mut revision = etag(&headers)?;
    let url = "/v1/connectors/github/github-example-org";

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
                Some(json!({"display_name": "Renamed"})),
            )
            .await?;
        assert_eq!(status, expected, "{media}: {body}");
        if status == StatusCode::OK {
            revision = etag(&headers)?;
        }
    }
    assert_eq!(harness.stub.workflows().await.len(), 3);
    Ok(())
}

#[tokio::test]
async fn a_merge_patch_cannot_clear_a_required_value_or_name_an_unknown_key() -> R {
    let harness = Harness::start(ADMIN_ROLE).await?;
    let (_, headers, created) = harness.create(TENANT_A, github(None)).await?;
    let revision = etag(&headers)?;
    let url = "/v1/connectors/github/github-example-org";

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
    let harness = Harness::start(ADMIN_ROLE).await?;
    let mut long_token = github(Some("long-token"));
    long_token["fields"]["github_token"] = json!("x".repeat(1_500_000));
    let mut many_organizations = github(Some("many-organizations"));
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
