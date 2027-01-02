use std::io;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use axum::Router;
use axum::body::Body;
use axum::http::Request;
use axum::routing::get;
use toolkit_security::SecurityContext;
use tower::ServiceExt;
use uuid::Uuid;

use crate::LogContextLayer;

pub const PROBE_MESSAGE: &str = "log context probe line";

// WORKAROUND: A second live dispatcher prevents tracing from caching callsite interest from another thread's no-op default.
static NOOP_DISPATCH: LazyLock<tracing::Dispatch> =
    LazyLock::new(|| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()));

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("probe request could not be built or served: {0}")]
    Request(String),
    #[error("runtime: {0}")]
    Runtime(#[from] io::Error),
    #[error("captured output is not JSON lines: {0}")]
    Json(#[from] serde_json::Error),
    #[error("no line carrying the probe message was captured")]
    ProbeLineMissing,
    #[error("the probe line carries no log_ctx span")]
    LogCtxSpanMissing,
}

#[derive(Clone, Debug, Default)]
struct SharedWriter(Arc<Mutex<Vec<u8>>>);

impl io::Write for SharedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut inner = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        inner.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SharedWriter {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

async fn probe_handler() -> &'static str {
    tracing::info!("{PROBE_MESSAGE}");
    "ok"
}

/// Everything a JSON subscriber captured while `f` ran.
pub fn capture_output(f: impl FnOnce()) -> String {
    LazyLock::force(&NOOP_DISPATCH);

    let writer = SharedWriter::default();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_writer(writer.clone())
        .with_max_level(tracing::Level::TRACE)
        .finish();

    tracing::subscriber::with_default(subscriber, f);

    let captured = writer.0.lock().unwrap_or_else(PoisonError::into_inner);
    String::from_utf8_lossy(&captured).into_owned()
}

/// Everything logged while one probe request travels the layer.
///
/// # Errors
/// The probe request could not be built or served.
pub fn capture_probe_output(
    layer: LogContextLayer,
    headers: &[(&str, &str)],
    tenant: Option<Uuid>,
) -> Result<String, CaptureError> {
    let mut outcome = Ok(());
    let output = capture_output(|| outcome = run_probe(layer, headers, tenant));
    outcome?;
    Ok(output)
}

/// # Errors
/// The probe line is missing from the captured output or carries no `log_ctx`
/// span.
pub fn capture_probe_line(
    layer: LogContextLayer,
    headers: &[(&str, &str)],
    tenant: Option<Uuid>,
) -> Result<(serde_json::Value, serde_json::Value), CaptureError> {
    let output = capture_probe_output(layer, headers, tenant)?;

    let lines = output
        .lines()
        .map(serde_json::from_str::<serde_json::Value>)
        .collect::<Result<Vec<_>, _>>()?;

    let probe_line = lines
        .into_iter()
        .find(|line| {
            line.pointer("/fields/message")
                .and_then(serde_json::Value::as_str)
                == Some(PROBE_MESSAGE)
        })
        .ok_or(CaptureError::ProbeLineMissing)?;

    let log_ctx = probe_line
        .pointer("/spans")
        .and_then(serde_json::Value::as_array)
        .and_then(|spans| {
            spans.iter().find(|span| {
                span.get("name").and_then(serde_json::Value::as_str) == Some("log_ctx")
            })
        })
        .cloned()
        .ok_or(CaptureError::LogCtxSpanMissing)?;

    Ok((probe_line, log_ctx))
}

fn run_probe(
    layer: LogContextLayer,
    headers: &[(&str, &str)],
    tenant: Option<Uuid>,
) -> Result<(), CaptureError> {
    let app = Router::new()
        .route("/probe", get(probe_handler))
        .layer(layer);

    let mut request = Request::builder().uri("/probe");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    if let Some(tenant_id) = tenant {
        let security = SecurityContext::builder()
            .subject_id(Uuid::from_u128(1))
            .subject_tenant_id(tenant_id)
            .build()
            .map_err(|e| CaptureError::Request(e.to_string()))?;
        request = request.extension(security);
    }
    let request = request
        .body(Body::empty())
        .map_err(|e| CaptureError::Request(e.to_string()))?;

    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    runtime
        .block_on(app.oneshot(request))
        .map_err(|e| CaptureError::Request(e.to_string()))?;
    Ok(())
}

/// One captured line: its message and the tenant it names, from its own
/// `tenant_id` field or else from its `log_ctx` span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantLine {
    pub message: String,
    pub tenant_id: Option<String>,
}

/// # Errors
/// The captured output is not JSON lines.
pub fn tenant_lines(output: &str) -> Result<Vec<TenantLine>, CaptureError> {
    output
        .lines()
        .map(|line| {
            let line = serde_json::from_str::<serde_json::Value>(line)?;
            let text = |pointer: &str| {
                line.pointer(pointer)
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            };
            let from_span = || {
                line.pointer("/spans")
                    .and_then(serde_json::Value::as_array)?
                    .iter()
                    .rev()
                    .find(|span| {
                        span.get("name").and_then(serde_json::Value::as_str) == Some("log_ctx")
                    })?
                    .get("tenant_id")?
                    .as_str()
                    .map(str::to_owned)
            };
            Ok(TenantLine {
                message: text("/fields/message").unwrap_or_default(),
                tenant_id: text("/fields/tenant_id").or_else(from_span),
            })
        })
        .collect()
}
