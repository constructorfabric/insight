use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use clickhouse::test::{Mock, handlers};
use insight_audit::{Action, Envelope, Record};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use toolkit::api::OpenApiRegistryImpl;
use toolkit_security::SecurityContext;
use tower::ServiceExt as _;
use uuid::Uuid;

use super::super::SERVICE;
use super::{PERSON, drained, tenant_b};
use crate::v3::api::AppState;
use crate::v3::api::admission::IngestAdmission;
use crate::v3::chat::ChatClient;
use crate::v3::domain::access::{Grantee, Level, PersonId, TenantId};
use crate::v3::domain::alerts::{Destinations, Limits};
use crate::v3::domain::definition::Definitions as _;
use crate::v3::domain::definition::{DefinitionId, DefinitionKind, DefinitionLabel};
use crate::v3::domain::folders::{FolderName, Folders as _};
use crate::v3::domain::query::metric_query::{People, Warehouse};
use crate::v3::domain::scoring::{IC_ROLE_ID, InputPerson, PresetReadings, default_formula};
use crate::v3::domain::sharing::{Grants, Shared};
use crate::v3::store::alert_schedule::memory::{MemoryDeliveries, MemorySchedule};
use crate::v3::store::alerts::memory::MemoryAlerts;
use crate::v3::store::dataset_tables::DatasetTables;
use crate::v3::store::datasets::memory::MemoryDatasets;
use crate::v3::store::definitions::memory::MemoryDefinitions;
use crate::v3::store::identity::IdentityClient;

const HEIR: Uuid = Uuid::from_u128(0x0192_a1b2_0000_7000_8000_0000_0000_0002);
const MEMBER: Uuid = Uuid::from_u128(0x0192_a1b2_0000_7000_8000_0000_0000_0003);
const FORMER: Uuid = Uuid::from_u128(0x0192_a1b2_0000_7000_8000_0000_0000_0004);
const SETUP_REQUEST: &str = "setup-request";
const REQUEST: &str = "request-under-test";
const METRIC: &str = "prs_open";
const DATASET: &str = "synthetic_events";
const BODY_LIMIT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy)]
enum Given {
    Nothing,
    FreeDatasetName,
    Dashboard,
    Folder,
    FolderAndDashboard,
    FolderHolding,
    PinnedDashboard,
    SharedDashboard,
    SharedFolder,
    Metric,
    SharedMetric,
    OrphanedDashboard,
    OrphanedFolder,
    Alert,
    DatasetToDrop,
    DatasetToFill,
}

#[derive(Debug, Clone, Copy)]
enum Expected {
    Seeded(&'static str),
    Named(&'static str),
    Answered(&'static str),
    Uuid(Uuid),
    SeededUuid(&'static str),
    AnsweredUuid(&'static str),
}

#[derive(Debug)]
struct Row {
    label: &'static str,
    given: Given,
    method: &'static str,
    path: &'static str,
    body: Option<Value>,
    action: Action,
    target_type: &'static str,
    target: Expected,
    details: Option<Value>,
}

struct Stand {
    clickhouse: Mock,
    definitions: Arc<MemoryDefinitions>,
    router: Router,
    records: mpsc::Receiver<Record>,
}

fn stand() -> Stand {
    let mut mock = Mock::new();
    mock.non_exhaustive();
    let url = mock.url().to_owned();
    let definitions = Arc::new(MemoryDefinitions::new());
    let alerts = Arc::new(MemoryAlerts::new());
    let (emitter, records) = insight_audit::Emitter::recording(SERVICE);
    let identity = IdentityClient::fixed(true)
        .with_administrators(&[PERSON, HEIR])
        .with_members(&[MEMBER, FORMER]);
    let datasets = crate::v3::api::Datasets::new(
        Arc::new(MemoryDatasets::at(chrono::Utc::now())),
        DatasetTables::new(insight_clickhouse::Client::new(
            insight_clickhouse::Config::new(&url, "insight_datasets"),
        )),
        "insight_datasets".to_owned(),
        50,
    );
    let state = AppState::new(
        Warehouse::for_tests(
            insight_clickhouse::Client::new(insight_clickhouse::Config::new(&url, "insight")),
            People::new("identity"),
        ),
        definitions.clone(),
        ChatClient::keyless(),
        identity,
        datasets,
        crate::v3::store::catalog::Catalog::fixed(Vec::new()),
    )
    .with_alerts(crate::v3::api::Alerts {
        store: alerts.clone(),
        tenants: alerts,
        schedule: Arc::new(MemorySchedule::new()),
        deliveries: Arc::new(MemoryDeliveries::new()),
        providers: BTreeMap::new(),
        limits: Limits::default(),
        destinations: Destinations::new(BTreeMap::from([("ops".to_owned(), "discord".to_owned())])),
    })
    .with_preset_scores(PresetReadings {
        not_applicable: HashSet::new(),
        now: vec![scored(PERSON, 2.0)],
        prior: vec![scored(PERSON, 1.0)],
    })
    .with_audit(emitter);
    let router = crate::v3::api::register_routes(
        Router::new(),
        &OpenApiRegistryImpl::new(),
        Arc::new(state),
        IngestAdmission::new(),
    );

    Stand {
        clickhouse: mock,
        definitions,
        router,
        records,
    }
}

fn scored(person: Uuid, value: f64) -> InputPerson {
    let values = default_formula()
        .pillars
        .iter()
        .flat_map(|pillar| pillar.metrics.iter())
        .map(|metric| (metric.id.clone(), value))
        .collect();

    InputPerson {
        id: person.to_string(),
        name: "Example Person".to_owned(),
        values,
        no_source_rows: BTreeSet::new(),
    }
}

fn context_of(tenant: TenantId) -> SecurityContext {
    SecurityContext::builder()
        .subject_id(PERSON)
        .subject_type("user")
        .subject_tenant_id(tenant.uuid())
        .build()
        .unwrap_or_else(|error| panic!("the context builds: {error}"))
}

fn id_of(raw: &str) -> DefinitionId {
    DefinitionId::parse(raw).unwrap_or_else(|error| panic!("`{raw}` is an id: {error}"))
}

impl Stand {
    async fn send(
        &self,
        correlation: &str,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {PERSON}"))
            .header("x-correlation-id", correlation)
            .header("content-type", "application/json")
            .extension(context_of(tenant_b()))
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
            .unwrap_or_else(|error| panic!("the request builds: {error}"));

        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .unwrap_or_else(|error| panic!("the router answers: {error}"));
        let status = response.status();
        let bytes = to_bytes(response.into_body(), BODY_LIMIT_BYTES)
            .await
            .unwrap_or_else(|error| panic!("the body is readable: {error}"));
        let answer = serde_json::from_slice(&bytes).unwrap_or(Value::Null);

        (status, answer)
    }

    async fn made(&self, label: &str, method: &str, path: &str, body: &Value) -> Value {
        let (status, answer) = self.send(SETUP_REQUEST, method, path, Some(body)).await;
        assert!(
            status.is_success(),
            "{label}: the setup {method} {path} answered {status}: {answer}"
        );

        answer
    }

    async fn dashboard(&self, label: &str) -> String {
        let made = self
            .made(label, "POST", "/v1/dashboards", &dashboard_body())
            .await;

        answered(label, &made, "id")
    }

    async fn folder(&self, label: &str) -> String {
        let made = self
            .made(label, "POST", "/v1/folders", &json!({ "name": "Team" }))
            .await;

        answered(label, &made, "id")
    }

    async fn metric(&self, raw: &str) -> String {
        let id = id_of(raw);
        self.definitions
            .scoped(tenant_b())
            .create(
                DefinitionKind::Metric,
                &id,
                &DefinitionLabel::of_id(&id),
                &json!({
                    "table": "gold.prs",
                    "fields": [{ "agg": "count", "type": "int", "as_name": "total" }]
                }),
            )
            .await
            .unwrap_or_else(|error| panic!("the metric is stored: {error}"));

        raw.to_owned()
    }

    fn a_free_dataset_name(&self) {
        self.clickhouse
            .add(handlers::provide(vec![String::from("Atomic")]));
        self.clickhouse.add(handlers::provide(Vec::<String>::new()));
        self.clickhouse.add(handlers::record_ddl());
    }

    async fn dataset(&self, label: &str) {
        self.a_free_dataset_name();
        self.made(
            label,
            "PUT",
            &format!("/v1/datasets/{DATASET}"),
            &json!({
                "title": "Events",
                "fields": [{ "name": "day", "path": "day", "type": "datetime", "default_clock": true }]
            }),
        )
        .await;
    }

    async fn shared(&self, label: &str, segment: &str, id: String) -> String {
        self.made(
            label,
            "PUT",
            &format!("/v1/{segment}/{id}/grants/{MEMBER}"),
            &json!({ "level": "viewer" }),
        )
        .await;

        id
    }

    async fn orphaned_dashboard(&self, label: &str) -> String {
        self.definitions
            .scoped(tenant_b())
            .seed_owned(
                &id_of("left_behind"),
                &json!({ "title": "Left behind", "widgets": [] }),
                PersonId::new(FORMER),
            )
            .await
            .unwrap_or_else(|error| panic!("{label}: the dashboard is seeded: {error}"));

        "left_behind".to_owned()
    }

    async fn orphaned_folder(&self, label: &str) -> String {
        let store = self.definitions.scoped(tenant_b());
        let name = FolderName::parse("Left")
            .unwrap_or_else(|error| panic!("{label}: the name parses: {error}"));
        let folder = store
            .create_folder(PersonId::new(FORMER), name)
            .await
            .unwrap_or_else(|error| panic!("{label}: the folder is seeded: {error}"));
        Grants::grant(
            &store,
            Shared::Folder(folder.id),
            Grantee::Person(PersonId::new(MEMBER)),
            Level::Viewer,
            PersonId::new(FORMER),
        )
        .await
        .unwrap_or_else(|error| panic!("{label}: the folder is shared: {error}"));

        folder.id.to_string()
    }

    async fn given(&self, label: &str, given: Given) -> BTreeMap<&'static str, String> {
        let mut seeded =
            BTreeMap::from([("member", MEMBER.to_string()), ("heir", HEIR.to_string())]);

        match given {
            Given::Nothing => {}

            Given::FreeDatasetName => self.a_free_dataset_name(),

            Given::Dashboard => {
                seeded.insert("dashboard", self.dashboard(label).await);
            }

            Given::Folder => {
                seeded.insert("folder", self.folder(label).await);
            }

            Given::FolderAndDashboard => {
                seeded.insert("folder", self.folder(label).await);
                seeded.insert("dashboard", self.dashboard(label).await);
            }

            Given::FolderHolding => {
                let folder = self.folder(label).await;
                let dashboard = self.dashboard(label).await;
                let entry = format!("/v1/folders/{folder}/dashboards/{dashboard}");
                self.made(label, "PUT", &entry, &Value::Null).await;
                seeded.insert("folder", folder);
                seeded.insert("dashboard", dashboard);
            }

            Given::PinnedDashboard => {
                let dashboard = self.dashboard(label).await;
                self.made(label, "PUT", &format!("/v1/pins/{dashboard}"), &Value::Null)
                    .await;
                seeded.insert("dashboard", dashboard);
            }

            Given::SharedDashboard => {
                let dashboard = self.dashboard(label).await;
                seeded.insert(
                    "dashboard",
                    self.shared(label, "dashboards", dashboard).await,
                );
            }

            Given::SharedFolder => {
                let folder = self.folder(label).await;
                seeded.insert("folder", self.shared(label, "folders", folder).await);
            }

            Given::Metric => {
                seeded.insert("metric", self.metric(METRIC).await);
            }

            Given::SharedMetric => {
                let metric = self.metric(METRIC).await;
                seeded.insert("metric", self.shared(label, "metrics", metric).await);
            }

            Given::OrphanedDashboard => {
                seeded.insert("dashboard", self.orphaned_dashboard(label).await);
            }

            Given::OrphanedFolder => {
                seeded.insert("folder", self.orphaned_folder(label).await);
            }

            Given::Alert => {
                self.metric(METRIC).await;
                let made = self.made(label, "POST", "/v1/alerts", &rule()).await;
                seeded.insert("alert", answered(label, &made, "id"));
            }

            Given::DatasetToDrop => {
                self.dataset(label).await;
                self.clickhouse.add(handlers::provide(vec![String::from(
                    "table_name, received_at, id",
                )]));
                self.clickhouse.add(handlers::record_ddl());
            }

            Given::DatasetToFill => {
                self.dataset(label).await;
                self.clickhouse.add(handlers::provide(Vec::<String>::new()));
                self.clickhouse.add(handlers::record_ddl());
            }
        }

        seeded
    }
}

fn answered(label: &str, answer: &Value, field: &str) -> String {
    answer[field]
        .as_str()
        .unwrap_or_else(|| panic!("{label}: the answer carries `{field}`: {answer}"))
        .to_owned()
}

fn filled(path: &str, seeded: &BTreeMap<&'static str, String>) -> String {
    seeded.iter().fold(path.to_owned(), |path, (key, value)| {
        path.replace(&format!("{{{key}}}"), value)
    })
}

fn rule() -> Value {
    json!({
        "name": "Too many open PRs",
        "metric": METRIC,
        "condition": { "rows": "one", "where": { "column": "total", "op": ">", "value": 10 } },
        "interval_secs": 300,
        "destination": "ops"
    })
}

fn revised_rule() -> Value {
    let mut body = rule();
    body["expected_revision"] = json!(1);

    body
}

fn dashboard_body() -> Value {
    json!({ "name": "Board", "body": { "title": "Board", "widgets": [] } })
}

#[expect(clippy::too_many_lines, reason = "one row per REST write route")]
fn rows() -> Vec<Row> {
    let row = |label, given, method, path, body, action, target_type, target| Row {
        label,
        given,
        method,
        path,
        body,
        action,
        target_type,
        target,
        details: None,
    };

    vec![
        row(
            "create a folder",
            Given::Nothing,
            "POST",
            "/v1/folders",
            Some(json!({ "name": "Team" })),
            Action::FolderCreated,
            "folder",
            Expected::Answered("id"),
        ),
        row(
            "rename a folder",
            Given::Folder,
            "PATCH",
            "/v1/folders/{folder}",
            Some(json!({ "name": "Renamed" })),
            Action::FolderUpdated,
            "folder",
            Expected::Seeded("folder"),
        ),
        row(
            "delete a folder",
            Given::Folder,
            "DELETE",
            "/v1/folders/{folder}",
            None,
            Action::FolderDeleted,
            "folder",
            Expected::Seeded("folder"),
        ),
        row(
            "file a dashboard in a folder",
            Given::FolderAndDashboard,
            "PUT",
            "/v1/folders/{folder}/dashboards/{dashboard}",
            None,
            Action::FolderDashboardAdded,
            "folder",
            Expected::Seeded("folder"),
        ),
        row(
            "take a dashboard out of a folder",
            Given::FolderHolding,
            "DELETE",
            "/v1/folders/{folder}/dashboards/{dashboard}",
            None,
            Action::FolderDashboardRemoved,
            "folder",
            Expected::Seeded("folder"),
        ),
        row(
            "create a dashboard",
            Given::Nothing,
            "POST",
            "/v1/dashboards",
            Some(dashboard_body()),
            Action::DefinitionCreated,
            "dashboard",
            Expected::Answered("id"),
        ),
        row(
            "replace a dashboard",
            Given::Dashboard,
            "PUT",
            "/v1/dashboards/{dashboard}",
            Some(dashboard_body()),
            Action::DefinitionUpdated,
            "dashboard",
            Expected::Seeded("dashboard"),
        ),
        row(
            "delete a dashboard",
            Given::Dashboard,
            "DELETE",
            "/v1/dashboards/{dashboard}",
            None,
            Action::DefinitionDeleted,
            "dashboard",
            Expected::Seeded("dashboard"),
        ),
        row(
            "delete a metric",
            Given::Metric,
            "DELETE",
            "/v1/metrics/{metric}",
            None,
            Action::DefinitionDeleted,
            "metric",
            Expected::Seeded("metric"),
        ),
        row(
            "duplicate a dashboard",
            Given::Dashboard,
            "POST",
            "/v1/dashboards/{dashboard}/duplicate",
            Some(json!({ "name": "Board copy" })),
            Action::DefinitionCreated,
            "dashboard",
            Expected::Answered("id"),
        ),
        row(
            "tag a dashboard",
            Given::Dashboard,
            "PUT",
            "/v1/dashboards/{dashboard}/tags",
            Some(json!({ "tags": ["Team"] })),
            Action::DashboardTagsSaved,
            "dashboard",
            Expected::Seeded("dashboard"),
        ),
        row(
            "pin a dashboard",
            Given::Dashboard,
            "PUT",
            "/v1/pins/{dashboard}",
            None,
            Action::PinCreated,
            "dashboard",
            Expected::Seeded("dashboard"),
        ),
        row(
            "unpin a dashboard",
            Given::PinnedDashboard,
            "DELETE",
            "/v1/pins/{dashboard}",
            None,
            Action::PinDeleted,
            "dashboard",
            Expected::Seeded("dashboard"),
        ),
        row(
            "grant a dashboard",
            Given::Dashboard,
            "PUT",
            "/v1/dashboards/{dashboard}/grants/{member}",
            Some(json!({ "level": "viewer" })),
            Action::GrantSaved,
            "dashboard",
            Expected::Seeded("dashboard"),
        ),
        row(
            "withdraw a dashboard grant",
            Given::SharedDashboard,
            "DELETE",
            "/v1/dashboards/{dashboard}/grants/{member}",
            None,
            Action::GrantDeleted,
            "dashboard",
            Expected::Seeded("dashboard"),
        ),
        row(
            "grant a folder",
            Given::Folder,
            "PUT",
            "/v1/folders/{folder}/grants/{member}",
            Some(json!({ "level": "viewer" })),
            Action::GrantSaved,
            "folder",
            Expected::Seeded("folder"),
        ),
        row(
            "withdraw a folder grant",
            Given::SharedFolder,
            "DELETE",
            "/v1/folders/{folder}/grants/{member}",
            None,
            Action::GrantDeleted,
            "folder",
            Expected::Seeded("folder"),
        ),
        row(
            "grant a metric",
            Given::Metric,
            "PUT",
            "/v1/metrics/{metric}/grants/{member}",
            Some(json!({ "level": "viewer" })),
            Action::GrantSaved,
            "metric",
            Expected::Seeded("metric"),
        ),
        row(
            "withdraw a metric grant",
            Given::SharedMetric,
            "DELETE",
            "/v1/metrics/{metric}/grants/{member}",
            None,
            Action::GrantDeleted,
            "metric",
            Expected::Seeded("metric"),
        ),
        Row {
            details: Some(json!({ "from": FORMER.to_string(), "to": HEIR.to_string() })),
            ..row(
                "transfer an orphaned dashboard",
                Given::OrphanedDashboard,
                "POST",
                "/v1/dashboards/{dashboard}/transfer",
                Some(json!({ "to": HEIR.to_string() })),
                Action::OwnerTransferred,
                "dashboard",
                Expected::Seeded("dashboard"),
            )
        },
        Row {
            details: Some(json!({ "from": FORMER.to_string(), "to": HEIR.to_string() })),
            ..row(
                "transfer an orphaned folder",
                Given::OrphanedFolder,
                "POST",
                "/v1/folders/{folder}/transfer",
                Some(json!({ "to": HEIR.to_string() })),
                Action::OwnerTransferred,
                "folder",
                Expected::Seeded("folder"),
            )
        },
        row(
            "create an alert",
            Given::Metric,
            "POST",
            "/v1/alerts",
            Some(rule()),
            Action::AlertCreated,
            "alert",
            Expected::AnsweredUuid("id"),
        ),
        row(
            "replace an alert",
            Given::Alert,
            "PUT",
            "/v1/alerts/{alert}",
            Some(revised_rule()),
            Action::AlertUpdated,
            "alert",
            Expected::SeededUuid("alert"),
        ),
        row(
            "disable an alert",
            Given::Alert,
            "POST",
            "/v1/alerts/{alert}/disable",
            Some(json!({ "expected_revision": 1 })),
            Action::AlertDisabled,
            "alert",
            Expected::SeededUuid("alert"),
        ),
        row(
            "enable an alert",
            Given::Alert,
            "POST",
            "/v1/alerts/{alert}/enable",
            Some(json!({ "expected_revision": 1 })),
            Action::AlertEnabled,
            "alert",
            Expected::SeededUuid("alert"),
        ),
        row(
            "delete an alert",
            Given::Alert,
            "DELETE",
            "/v1/alerts/{alert}",
            None,
            Action::AlertDeleted,
            "alert",
            Expected::SeededUuid("alert"),
        ),
        row(
            "declare a dataset",
            Given::FreeDatasetName,
            "PUT",
            "/v1/datasets/synthetic_events",
            Some(json!({
                "title": "Events",
                "fields": [{ "name": "day", "path": "day", "type": "datetime", "default_clock": true }]
            })),
            Action::DatasetSaved,
            "dataset",
            Expected::Named(DATASET),
        ),
        row(
            "delete a dataset",
            Given::DatasetToDrop,
            "DELETE",
            "/v1/datasets/synthetic_events",
            None,
            Action::DatasetDeleted,
            "dataset",
            Expected::Named(DATASET),
        ),
        row(
            "ingest a batch of records",
            Given::DatasetToFill,
            "POST",
            "/v1/raw-data/batch?dataset=synthetic_events",
            Some(json!([{ "key": "a", "raw_data": { "key": "a" } }])),
            Action::DatasetRecordsIngested,
            "dataset",
            Expected::Named(DATASET),
        ),
        row(
            "save a scoring config",
            Given::Nothing,
            "PUT",
            "/v1/scoring/config",
            Some(
                serde_json::to_value(default_formula())
                    .unwrap_or_else(|error| panic!("the default formula encodes: {error}")),
            ),
            Action::ScoringConfigSaved,
            "scoring_config",
            Expected::Uuid(IC_ROLE_ID),
        ),
        row(
            "run scoring",
            Given::Nothing,
            "POST",
            "/v1/scoring/runs",
            Some(json!({})),
            Action::ScoringRunPublished,
            "scoring_run",
            Expected::Answered("run_id"),
        ),
    ]
}

fn seeded_id(label: &str, seeded: &BTreeMap<&'static str, String>, key: &str) -> String {
    seeded
        .get(key)
        .unwrap_or_else(|| panic!("{label}: the setup seeds `{key}`"))
        .clone()
}

fn hyphenated(label: &str, raw: &str) -> String {
    Uuid::parse_str(raw)
        .unwrap_or_else(|error| panic!("{label}: `{raw}` is a uuid: {error}"))
        .hyphenated()
        .to_string()
}

fn expected_id(row: &Row, seeded: &BTreeMap<&'static str, String>, answer: &Value) -> String {
    let label = row.label;
    match row.target {
        Expected::Seeded(key) => seeded_id(label, seeded, key),

        Expected::Named(id) => id.to_owned(),

        Expected::Answered(field) => answered(label, answer, field),

        Expected::Uuid(id) => id.to_string(),

        Expected::SeededUuid(key) => hyphenated(label, &seeded_id(label, seeded, key)),

        Expected::AnsweredUuid(field) => hyphenated(label, &answered(label, answer, field)),
    }
}

fn assert_one_event(row: &Row, seen: &[Envelope], expected_id: &str) {
    let label = row.label;
    assert_eq!(seen.len(), 1, "{label}: one write is one event: {seen:?}");
    let event = &seen[0];
    assert_eq!(event.action, row.action, "{label}: action");
    assert_eq!(
        Uuid::from(event.tenant_id),
        tenant_b().uuid(),
        "{label}: tenant"
    );
    assert_eq!(event.actor.id, PERSON.to_string(), "{label}: actor");
    assert_eq!(
        event.target.target_type, row.target_type,
        "{label}: target type"
    );
    assert_eq!(event.target.id, expected_id, "{label}: target id");
    assert_eq!(event.request_id, REQUEST, "{label}: request id");
    if let Some(details) = &row.details {
        assert_eq!(&event.details, details, "{label}: details");
    }
}

#[tokio::test]
async fn each_rest_write_emits_one_event_with_its_action_and_target() {
    for row in rows() {
        let mut stand = stand();
        let seeded = stand.given(row.label, row.given).await;
        let setup = drained(&mut stand.records);
        assert!(
            setup.iter().all(|event| event.request_id == SETUP_REQUEST),
            "{}: only the setup emitted so far: {setup:?}",
            row.label
        );

        let path = filled(row.path, &seeded);
        let (status, answer) = stand
            .send(REQUEST, row.method, &path, row.body.as_ref())
            .await;

        assert!(
            status.is_success(),
            "{}: {} {path} answered {status}: {answer}",
            row.label,
            row.method
        );
        let expected = expected_id(&row, &seeded, &answer);
        assert_one_event(&row, &drained(&mut stand.records), &expected);
    }
}
