use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::domain::connector_schedules::resources::Resources;

static PROCESS_TOKEN: LazyLock<String> =
    LazyLock::new(|| Uuid::new_v4().simple().to_string()[..8].to_owned());
static NEXT_CONNECTOR: AtomicU64 = AtomicU64::new(0);

// INVARIANT: Live tests hold this lock across all reads and changes to ingestion_history.sync_events.
pub(crate) static SYNC_EVENTS_LOCK: Mutex<()> = Mutex::const_new(());

// INVARIANT: a live test that writes connector_cutover_pause holds this lock for writing. A live test
// that resumes or starts a sync holds it for reading: a cutover pauses every instance.
pub(crate) static CUTOVER_LOCK: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

pub(crate) fn connector_name() -> String {
    let sequence = NEXT_CONNECTOR.fetch_add(1, Ordering::Relaxed);
    format!("test-{}-{sequence:x}", *PROCESS_TOKEN)
}

#[derive(Debug, Deserialize)]
pub(crate) struct ResourceParameterFixture {
    pub(crate) parameters: ResourceParameterNames,
    pub(crate) cases: Vec<ResourceParameterCase>,
}

impl ResourceParameterFixture {
    pub(crate) fn load() -> serde_json::Result<Self> {
        serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../../tests/fixtures/connector-resource-parameters.json"
        )))
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct ResourceParameterNames {
    pub(crate) sync: String,
    pub(crate) dbt: String,
    pub(crate) identity: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ResourceParameterCase {
    pub(crate) name: String,
    pub(crate) requested: Resources,
    pub(crate) defaults: Resources,
    pub(crate) sync_resources: String,
    pub(crate) dbt_pod_patch: String,
    pub(crate) identity_pod_patch: String,
}

/// A request context of `subject` in `tenant`. Its bearer token is a view-as token of
/// `act` when `act` is set, and an own-session token otherwise.
pub(crate) fn audited_caller(
    tenant: Uuid,
    subject: Uuid,
    act: Option<&str>,
) -> anyhow::Result<toolkit_security::SecurityContext> {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    let claims = match act {
        Some(admin) => serde_json::json!({"sub": subject, "act": {"sub": admin}}),
        None => serde_json::json!({"sub": subject}),
    };
    let token = format!(
        "{}.{}.signature",
        URL_SAFE_NO_PAD.encode(br#"{"alg":"ES256"}"#),
        URL_SAFE_NO_PAD.encode(claims.to_string()),
    );
    toolkit_security::SecurityContext::builder()
        .subject_id(subject)
        .subject_type("user")
        .subject_tenant_id(tenant)
        .bearer_token(token)
        .build()
        .map_err(|error| anyhow::anyhow!("security context: {error:?}"))
}

/// Takes every audit record emitted so far.
pub(crate) fn drain(
    audit: &mut tokio::sync::mpsc::Receiver<insight_audit::Record>,
) -> Vec<insight_audit::Record> {
    std::iter::from_fn(|| audit.try_recv().ok()).collect()
}

/// Adds the extensions that the instance status reads: the catalog and no Secret store.
pub(crate) fn with_instance_status(router: axum::Router) -> serde_json::Result<axum::Router> {
    let catalog = crate::domain::connector_catalog::load(true)?;
    Ok(router
        .layer(axum::Extension(std::sync::Arc::new(catalog)))
        .layer(axum::Extension(
            None::<std::sync::Arc<dyn crate::domain::connector_instances::store::ConnectorStore>>,
        )))
}

// INVARIANT: the client sends plain `RowBinary` only to this host, and the mock answers in it.
const MOCKED_HOST: &str = "mocked.clickhouse.test";

type Configured = std::sync::Arc<std::sync::Mutex<Vec<[String; 3]>>>;

#[derive(Debug, Clone)]
struct Front {
    mock: String,
    client: reqwest::Client,
    configured: Configured,
}

const STATUS_READS: [&str; 6] = [
    "AS sealed_at",
    "AS interval_ms",
    "AS winner",
    "schedule_suspended",
    "finished_status",
    "result_event",
];

static MEMBERSHIP: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"connector = '([^']*)' AND source_id = '([^']*)' AND insight_tenant_id = '([^']*)'",
    )
    .unwrap_or_else(|error| panic!("the membership pattern does not compile: {error}"))
});

/// A ClickHouse address for a test whose `clickhouse::test::Mock` answers its requests in order.
/// It answers the reads of the instance status, and sends every other request to the mock. An
/// instance is configured in the ledger once the mock answers a membership read for it with a row,
/// and each `[connector, tenant, source id]` in `configured` is configured from the start.
// WORKAROUND: the mock has no handler for a request that the test did not expect.
pub(crate) async fn ledger_front(mock: &str, configured: &[[&str; 3]]) -> std::io::Result<String> {
    let configured = configured
        .iter()
        .map(|instance| instance.map(str::to_owned))
        .collect();
    let front = Front {
        mock: mock.replace(MOCKED_HOST, "127.0.0.1"),
        client: reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(std::io::Error::other)?,
        configured: std::sync::Arc::new(std::sync::Mutex::new(configured)),
    };
    let app = axum::Router::new().fallback(answer).with_state(front);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{MOCKED_HOST}:{}", listener.local_addr()?.port());
    tokio::spawn(async move { axum::serve(listener, app).await });
    Ok(url)
}

async fn answer(
    axum::extract::State(front): axum::extract::State<Front>,
    uri: axum::http::Uri,
    sql: axum::body::Bytes,
) -> axum::response::Response {
    use axum::response::IntoResponse;

    let text = String::from_utf8_lossy(&sql).into_owned();
    if STATUS_READS.iter().any(|marker| text.contains(marker)) {
        return status_rows(&front.configured, &text, uri.query().unwrap_or_default())
            .into_response();
    }

    let target = format!("{}{uri}", front.mock);
    let Ok(answer) = front.client.post(target).body(sql).send().await else {
        return axum::http::StatusCode::BAD_GATEWAY.into_response();
    };
    let status = answer.status();
    let body = answer.bytes().await.unwrap_or_default();
    if status.is_success()
        && !body.is_empty()
        && let Some(names) = MEMBERSHIP.captures(&text)
    {
        let instance = [&names[1], &names[3], &names[2]].map(str::to_owned);
        if let Ok(mut configured) = front.configured.lock() {
            configured.push(instance);
        }
    }
    (
        axum::http::StatusCode::from_u16(status.as_u16()).unwrap_or_default(),
        body,
    )
        .into_response()
}

fn status_rows(configured: &Configured, sql: &str, query: &str) -> Vec<u8> {
    let mut rows = Vec::new();
    if sql.contains("AS sealed_at") {
        put_string(&mut rows, "front-tick");
        rows.extend_from_slice(&0_i64.to_le_bytes());
    } else if sql.contains("AS interval_ms") {
        rows.extend_from_slice(&[0; 16]);
    } else if sql.contains("schedule_suspended") {
        let instances = configured.lock().map(|c| c.clone()).unwrap_or_default();
        for instance in instances
            .iter()
            .filter(|[_, tenant, _]| query.contains(tenant.as_str()))
        {
            for column in instance {
                put_string(&mut rows, column);
            }
            rows.push(0);
            put_string(&mut rows, "");
            put_string(&mut rows, "");
            rows.push(0);
        }
    }
    rows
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
