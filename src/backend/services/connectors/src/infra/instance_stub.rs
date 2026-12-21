use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::cluster::Cluster;
use super::connector_secrets::KubernetesStore;

pub(crate) const NAMESPACE: &str = "example";
pub(crate) const SECRETS_NAMESPACE: &str = "example-connector-secrets";
pub(crate) const RECONCILE_LOOP: &str = "example-reconcile-loop";
pub(crate) const RECONCILE_ACCOUNT: &str = "example-reconcile";

#[derive(Debug, Default)]
struct StubState {
    secrets: BTreeMap<String, Value>,
    version: u64,
    workflows: Vec<Value>,
    submitted: Vec<Value>,
    refuse_workflows: bool,
    expire_workflows_on_delete: bool,
    refuse_workflow_lists: Option<(u16, &'static str)>,
    refuse_workflow_deletes: Option<(u16, &'static str)>,
    refuse_secret_writes: Option<(u16, &'static str)>,
    ignore_label_selector: bool,
    endless_pages: Option<Duration>,
    put_after_next_list: Option<Value>,
    lists: Vec<ListCall>,
}

#[derive(Debug, Clone)]
pub(crate) struct ListCall {
    pub(crate) selector: String,
    pub(crate) served: Vec<String>,
}

pub(crate) struct InstanceStub {
    client: kube::Client,
    state: Arc<Mutex<StubState>>,
    task: tokio::task::JoinHandle<()>,
}

impl std::fmt::Debug for InstanceStub {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("InstanceStub")
            .finish_non_exhaustive()
    }
}

impl Drop for InstanceStub {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl InstanceStub {
    pub(crate) async fn start() -> Result<Self, Box<dyn std::error::Error>> {
        let state = Arc::new(Mutex::new(StubState::default()));
        let secrets = format!("/api/v1/namespaces/{SECRETS_NAMESPACE}/secrets");
        let argo = format!("/apis/argoproj.io/v1alpha1/namespaces/{NAMESPACE}");
        let app = Router::new()
            .route(&secrets, get(list).post(create))
            .route(
                &format!("{secrets}/{{name}}"),
                axum::routing::put(replace).delete(delete),
            )
            .route(
                &format!("{argo}/cronworkflows/{{name}}"),
                get(reconcile_loop),
            )
            .route(
                &format!("{argo}/workflows"),
                get(list_workflows).post(submit),
            )
            .route(
                &format!("{argo}/workflows/{{name}}"),
                axum::routing::delete(delete_workflow),
            )
            .with_state(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let config = kube::Config::new(format!("http://{}", listener.local_addr()?).parse()?);
        let client = kube::Client::try_from(config)?;
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self {
            client,
            state,
            task,
        })
    }

    pub(crate) fn store(&self) -> KubernetesStore {
        KubernetesStore::new(self.client.clone(), SECRETS_NAMESPACE)
    }

    pub(crate) fn cluster(&self) -> Cluster {
        Cluster::new(self.client.clone(), NAMESPACE)
            .with_reconcile_workflow(RECONCILE_LOOP.to_owned())
    }

    pub(crate) async fn secrets(&self) -> Vec<Value> {
        self.state.lock().await.secrets.values().cloned().collect()
    }

    pub(crate) async fn put_secret(&self, secret: Value) {
        put(&mut *self.state.lock().await, secret);
    }

    pub(crate) async fn put_secret_after_next_list(&self, secret: Value) {
        self.state.lock().await.put_after_next_list = Some(secret);
    }

    pub(crate) async fn list_calls(&self) -> Vec<ListCall> {
        self.state.lock().await.lists.clone()
    }

    pub(crate) async fn workflows(&self) -> Vec<Value> {
        self.state.lock().await.workflows.clone()
    }

    pub(crate) async fn submitted(&self) -> Vec<Value> {
        self.state.lock().await.submitted.clone()
    }

    pub(crate) async fn put_workflow(&self, workflow: Value) {
        self.state.lock().await.workflows.push(workflow);
    }

    pub(crate) async fn expire_workflows_on_delete(&self) {
        self.state.lock().await.expire_workflows_on_delete = true;
    }

    pub(crate) async fn refuse_workflow_lists(&self, code: u16, reason: &'static str) {
        self.state.lock().await.refuse_workflow_lists = Some((code, reason));
    }

    pub(crate) async fn refuse_workflow_deletes(&self, code: u16, reason: &'static str) {
        self.state.lock().await.refuse_workflow_deletes = Some((code, reason));
    }

    pub(crate) async fn refuse_workflows(&self) {
        self.state.lock().await.refuse_workflows = true;
    }

    pub(crate) async fn refuse_secret_writes(&self, code: u16, reason: &'static str) {
        self.state.lock().await.refuse_secret_writes = Some((code, reason));
    }

    pub(crate) async fn ignore_label_selector(&self) {
        self.state.lock().await.ignore_label_selector = true;
    }

    pub(crate) async fn serve_endless_empty_pages(&self, delay: Duration) {
        self.state.lock().await.endless_pages = Some(delay);
    }
}

fn put(state: &mut StubState, mut secret: Value) {
    state.version += 1;
    secret["metadata"]["resourceVersion"] = json!(state.version.to_string());
    let name = secret["metadata"]["name"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    state.secrets.insert(name, secret);
}

fn status(code: u16, reason: &str) -> Response {
    let status = StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body = json!({
        "apiVersion": "v1", "kind": "Status", "status": "Failure",
        "message": "synthetic refusal", "reason": reason, "code": code
    });
    (status, Json(body)).into_response()
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    #[serde(rename = "labelSelector")]
    label_selector: Option<String>,
    #[serde(rename = "fieldSelector")]
    field_selector: Option<String>,
}

fn selected(secret: &Value, selector: &str) -> bool {
    selector
        .split(',')
        .filter(|term| !term.is_empty())
        .all(|term| match term.split_once('=') {
            Some((key, value)) => secret["metadata"]["labels"][key] == value,
            None => !secret["metadata"]["labels"][term].is_null(),
        })
}

async fn list(
    State(state): State<Arc<Mutex<StubState>>>,
    Query(query): Query<ListQuery>,
) -> Json<Value> {
    let mut state = state.lock().await;
    let selector = query.label_selector.unwrap_or_default();
    if let Some(delay) = state.endless_pages {
        state.lists.push(ListCall {
            selector,
            served: Vec::new(),
        });
        drop(state);
        tokio::time::sleep(delay).await;
        return Json(json!({
            "apiVersion": "v1", "kind": "SecretList",
            "metadata": {"continue": "example-next-page"}, "items": []
        }));
    }
    let every_label = state.ignore_label_selector;
    let name = query
        .field_selector
        .as_deref()
        .and_then(|fields| fields.strip_prefix("metadata.name="));
    let items: Vec<Value> = state
        .secrets
        .values()
        .filter(|secret| every_label || selected(secret, &selector))
        .filter(|secret| name.is_none_or(|name| secret["metadata"]["name"] == name))
        .cloned()
        .collect();
    let served = items
        .iter()
        .filter_map(|secret| secret["metadata"]["name"].as_str().map(str::to_owned))
        .collect();
    state.lists.push(ListCall { selector, served });
    if let Some(secret) = state.put_after_next_list.take() {
        put(&mut state, secret);
    }
    Json(json!({"apiVersion": "v1", "kind": "SecretList", "metadata": {}, "items": items}))
}

async fn create(
    State(state): State<Arc<Mutex<StubState>>>,
    Json(mut secret): Json<Value>,
) -> Response {
    let mut state = state.lock().await;
    if let Some((code, reason)) = state.refuse_secret_writes {
        return status(code, reason);
    }
    let name = secret["metadata"]["name"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    if state.secrets.contains_key(&name) {
        return status(409, "AlreadyExists");
    }
    state.version += 1;
    secret["metadata"]["resourceVersion"] = json!(state.version.to_string());
    secret["metadata"]["creationTimestamp"] = json!("2026-12-16T10:00:00Z");
    secret["metadata"]["namespace"] = json!(SECRETS_NAMESPACE);
    state.secrets.insert(name, secret.clone());
    (StatusCode::CREATED, Json(secret)).into_response()
}

async fn replace(
    State(state): State<Arc<Mutex<StubState>>>,
    Path(name): Path<String>,
    Json(mut secret): Json<Value>,
) -> Response {
    let mut state = state.lock().await;
    let Some(current) = state.secrets.get(&name) else {
        return status(404, "NotFound");
    };
    if current["metadata"]["resourceVersion"] != secret["metadata"]["resourceVersion"] {
        return status(409, "Conflict");
    }
    let created = current["metadata"]["creationTimestamp"].clone();
    state.version += 1;
    secret["metadata"]["resourceVersion"] = json!(state.version.to_string());
    secret["metadata"]["creationTimestamp"] = created;
    state.secrets.insert(name, secret.clone());
    Json(secret).into_response()
}

async fn delete(
    State(state): State<Arc<Mutex<StubState>>>,
    Path(name): Path<String>,
    body: Option<Json<Value>>,
) -> Response {
    let mut state = state.lock().await;
    let Some(current) = state.secrets.get(&name) else {
        return status(404, "NotFound");
    };
    let expected = body.map(|Json(body)| body["preconditions"]["resourceVersion"].clone());
    if expected.is_some_and(|expected| {
        !expected.is_null() && expected != current["metadata"]["resourceVersion"]
    }) {
        return status(409, "Conflict");
    }
    let removed = state.secrets.remove(&name).unwrap_or_default();
    Json(removed).into_response()
}

async fn reconcile_loop(Path(name): Path<String>) -> Response {
    if name != RECONCILE_LOOP {
        return status(404, "NotFound");
    }
    Json(json!({
        "apiVersion": "argoproj.io/v1alpha1", "kind": "CronWorkflow",
        "metadata": {
            "name": RECONCILE_LOOP, "namespace": NAMESPACE,
            "labels": {"workflows.argoproj.io/controller-instanceid": "example-controller"}
        },
        "spec": {"schedules": ["*/15 * * * *"], "workflowSpec": {"serviceAccountName": RECONCILE_ACCOUNT}}
    }))
    .into_response()
}

async fn submit(
    State(state): State<Arc<Mutex<StubState>>>,
    Json(mut workflow): Json<Value>,
) -> Response {
    let mut state = state.lock().await;
    if state.refuse_workflows {
        return status(403, "Forbidden");
    }
    workflow["metadata"]["uid"] = json!("example-workflow-uid");
    state.workflows.push(workflow.clone());
    state.submitted.push(workflow.clone());
    (StatusCode::CREATED, Json(workflow)).into_response()
}

async fn list_workflows(
    State(state): State<Arc<Mutex<StubState>>>,
    Query(query): Query<ListQuery>,
) -> Response {
    let selector = query.label_selector.unwrap_or_default();
    let state = state.lock().await;
    if let Some((code, reason)) = state.refuse_workflow_lists {
        return status(code, reason);
    }
    let items: Vec<&Value> = state
        .workflows
        .iter()
        .filter(|workflow| selected(workflow, &selector))
        .collect();
    let list = json!({
        "apiVersion": "argoproj.io/v1alpha1", "kind": "WorkflowList", "metadata": {}, "items": items
    });
    Json(list).into_response()
}

async fn delete_workflow(
    State(state): State<Arc<Mutex<StubState>>>,
    Path(name): Path<String>,
) -> Response {
    let mut state = state.lock().await;
    if let Some((code, reason)) = state.refuse_workflow_deletes {
        return status(code, reason);
    }
    let Some(at) = state
        .workflows
        .iter()
        .position(|workflow| workflow["metadata"]["name"] == name.as_str())
    else {
        return status(404, "NotFound");
    };
    let removed = state.workflows.remove(at);
    if state.expire_workflows_on_delete {
        return status(404, "NotFound");
    }
    Json(removed).into_response()
}
