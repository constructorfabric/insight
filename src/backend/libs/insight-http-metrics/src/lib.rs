//! INVARIANT: instruments record into the global meter provider, so this
//! crate's `opentelemetry` major must match the toolkit's — a different
//! major is a different global, and recording silently no-ops.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Instant;

use axum::extract::MatchedPath;
use axum::http::Request;
use axum::response::Response;
use opentelemetry::metrics::{Counter, Histogram, Meter};
use opentelemetry::{KeyValue, global};
use toolkit_security::SecurityContext;
use tower::{Layer, Service};

// Same buckets as the toolkit's client layer, so the two sides' percentiles
// stay comparable.
const DURATION_BOUNDARIES_SECS: &[f64] = &[
    0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 150.0, 300.0, 600.0,
];

fn normalize_method(method: &axum::http::Method) -> &'static str {
    use axum::http::Method;
    match *method {
        Method::GET => "GET",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::DELETE => "DELETE",
        Method::PATCH => "PATCH",
        Method::HEAD => "HEAD",
        Method::OPTIONS => "OPTIONS",
        Method::CONNECT => "CONNECT",
        Method::TRACE => "TRACE",
        _ => "_OTHER",
    }
}

const TENANT_ATTRIBUTE: &str = "insight.tenant_id";

fn status_class(status: axum::http::StatusCode) -> &'static str {
    match status.as_u16() / 100 {
        1 => "1xx",
        2 => "2xx",
        3 => "3xx",
        4 => "4xx",
        5 => "5xx",
        _ => "_OTHER",
    }
}

// SAFETY: the tenant comes only from the verified `SecurityContext`, never
// from a header or the Host, so a caller cannot forge or inflate the label.
fn tenant_label<B>(req: &Request<B>) -> Option<String> {
    let security = req.extensions().get::<SecurityContext>()?;
    if security.is_anonymous() {
        return None;
    }
    Some(security.subject_tenant_id().to_string())
}

#[derive(Clone)]
pub struct ServerMetricsLayer {
    duration: Histogram<f64>,
    tenant_requests: Counter<u64>,
}

impl ServerMetricsLayer {
    /// Registers against the global meter; `gear_name` is the
    /// instrumentation scope.
    #[must_use]
    pub fn new(gear_name: &str) -> Self {
        let scope = opentelemetry::InstrumentationScope::builder(gear_name.to_owned()).build();
        let meter = global::meter_with_scope(scope);
        Self::with_meter(&meter)
    }

    #[must_use]
    pub fn with_meter(meter: &Meter) -> Self {
        let duration = meter
            .f64_histogram("http.server.request.duration")
            .with_description("Duration of inbound HTTP server requests")
            .with_unit("s")
            .with_boundaries(DURATION_BOUNDARIES_SECS.to_vec())
            .build();
        // INVARIANT: only tenant x status class, never route or method. This keeps
        // the stream below the SDK cardinality limit of 2000 with 100 tenants.
        let tenant_requests = meter
            .u64_counter("http.server.tenant.requests")
            .with_description("Inbound HTTP server requests per tenant")
            .with_unit("{request}")
            .build();
        Self {
            duration,
            tenant_requests,
        }
    }
}

impl<S> Layer<S> for ServerMetricsLayer {
    type Service = ServerMetricsService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        ServerMetricsService {
            inner,
            duration: self.duration.clone(),
            tenant_requests: self.tenant_requests.clone(),
        }
    }
}

#[derive(Clone)]
pub struct ServerMetricsService<S> {
    inner: S,
    duration: Histogram<f64>,
    tenant_requests: Counter<u64>,
}

impl<S, ReqBody> Service<Request<ReqBody>> for ServerMetricsService<S>
where
    S: Service<Request<ReqBody>, Response = Response> + Clone + Send + 'static,
    S::Future: Send,
    ReqBody: Send + 'static,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: Request<ReqBody>) -> Self::Future {
        let route = req
            .extensions()
            .get::<MatchedPath>()
            .map(|matched| matched.as_str().to_owned());
        let method = normalize_method(req.method());
        let tenant = tenant_label(&req);
        let duration = self.duration.clone();
        let tenant_requests = self.tenant_requests.clone();

        // INVARIANT: call the instance that was poll_ready'd (Tower contract).
        let clone = self.inner.clone();
        let mut inner = std::mem::replace(&mut self.inner, clone);

        Box::pin(async move {
            let start = Instant::now();
            let result = inner.call(req).await;
            let elapsed = start.elapsed().as_secs_f64();

            if let Ok(response) = &result {
                if let Some(tenant) = tenant {
                    tenant_requests.add(
                        1,
                        &[
                            KeyValue::new(TENANT_ATTRIBUTE, tenant),
                            KeyValue::new(
                                "http.response.status_class",
                                status_class(response.status()),
                            ),
                        ],
                    );
                }

                let mut attrs = vec![
                    KeyValue::new("http.request.method", method),
                    KeyValue::new(
                        "http.response.status_code",
                        i64::from(response.status().as_u16()),
                    ),
                ];
                if let Some(route) = route {
                    attrs.push(KeyValue::new("http.route", route));
                }
                duration.record(elapsed, &attrs);
            }

            result
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::body::Body;
    use axum::http::StatusCode;
    use axum::routing::get;
    use opentelemetry::metrics::MeterProvider;
    use opentelemetry_sdk::metrics::data::{AggregatedMetrics, HistogramDataPoint, MetricData};
    use opentelemetry_sdk::metrics::{InMemoryMetricExporter, SdkMeterProvider};
    use tower::ServiceExt;

    type R = Result<(), Box<dyn std::error::Error>>;

    fn test_provider() -> (SdkMeterProvider, InMemoryMetricExporter) {
        let exporter = InMemoryMetricExporter::default();
        let provider = SdkMeterProvider::builder()
            .with_periodic_exporter(exporter.clone())
            .build();
        (provider, exporter)
    }

    fn find_duration_point(
        exporter: &InMemoryMetricExporter,
        expected: &[(&str, &str)],
    ) -> Option<HistogramDataPoint<f64>> {
        let batches = exporter.get_finished_metrics().ok()?;
        for rm in &batches {
            for sm in rm.scope_metrics() {
                for metric in sm.metrics() {
                    if metric.name() != "http.server.request.duration" {
                        continue;
                    }
                    let AggregatedMetrics::F64(MetricData::Histogram(hist)) = metric.data() else {
                        continue;
                    };
                    for dp in hist.data_points() {
                        let matches = expected.iter().all(|(k, v)| {
                            dp.attributes()
                                .any(|kv| kv.key.as_str() == *k && kv.value.to_string() == *v)
                        });
                        if matches {
                            return Some(dp.clone());
                        }
                    }
                }
            }
        }
        None
    }

    #[tokio::test]
    async fn records_route_template_not_raw_path() -> R {
        let (provider, exporter) = test_provider();
        let layer = ServerMetricsLayer::with_meter(&provider.meter("test"));

        let app = Router::new()
            .route("/users/{id}", get(async || StatusCode::OK))
            .layer(layer);
        let req = Request::builder()
            .method(axum::http::Method::GET)
            .uri("/users/123")
            .body(Body::empty())?;

        let resp = app.oneshot(req).await?;
        assert_eq!(resp.status(), StatusCode::OK);

        provider.force_flush()?;
        let point = find_duration_point(
            &exporter,
            &[
                ("http.request.method", "GET"),
                ("http.route", "/users/{id}"),
                ("http.response.status_code", "200"),
            ],
        )
        .ok_or("a data point with the route template should be exported")?;
        assert_eq!(point.count(), 1, "exactly one observation recorded");
        assert!(
            point
                .attributes()
                .all(|kv| kv.value.to_string() != "/users/123"),
            "raw path must never become a label"
        );
        Ok(())
    }

    #[tokio::test]
    async fn records_error_status_codes() -> R {
        let (provider, exporter) = test_provider();
        let layer = ServerMetricsLayer::with_meter(&provider.meter("test"));

        let app = Router::new()
            .route("/boom", get(async || StatusCode::INTERNAL_SERVER_ERROR))
            .layer(layer);
        let req = Request::builder().uri("/boom").body(Body::empty())?;

        app.oneshot(req).await?;

        provider.force_flush()?;
        let point = find_duration_point(
            &exporter,
            &[
                ("http.route", "/boom"),
                ("http.response.status_code", "500"),
            ],
        )
        .ok_or("a data point for the 5xx response should be exported")?;
        assert_eq!(point.count(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn unmatched_request_omits_route_attribute() -> R {
        let (provider, exporter) = test_provider();
        let layer = ServerMetricsLayer::with_meter(&provider.meter("test"));

        let app = Router::new()
            .route("/known", get(async || StatusCode::OK))
            .layer(layer);
        let req = Request::builder().uri("/nope").body(Body::empty())?;

        let resp = app.oneshot(req).await?;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        provider.force_flush()?;
        let point = find_duration_point(&exporter, &[("http.response.status_code", "404")])
            .ok_or("the 404 should still be observed")?;
        assert!(
            point.attributes().all(|kv| kv.key.as_str() != "http.route"),
            "no matched route means no http.route label"
        );
        Ok(())
    }

    fn tenant_context(tenant: u128) -> Result<SecurityContext, Box<dyn std::error::Error>> {
        Ok(SecurityContext::builder()
            .subject_id(uuid::Uuid::from_u128(1))
            .subject_tenant_id(uuid::Uuid::from_u128(tenant))
            .build()?)
    }

    fn attribute(dp_attrs: &[KeyValue], key: &str) -> Option<String> {
        dp_attrs
            .iter()
            .find(|kv| kv.key.as_str() == key)
            .map(|kv| kv.value.to_string())
    }

    fn tenant_points(exporter: &InMemoryMetricExporter) -> Vec<(String, String, u64)> {
        let Ok(batches) = exporter.get_finished_metrics() else {
            return Vec::new();
        };
        let mut points = Vec::new();
        for rm in &batches {
            for sm in rm.scope_metrics() {
                for metric in sm.metrics() {
                    let AggregatedMetrics::U64(MetricData::Sum(sum)) = metric.data() else {
                        continue;
                    };
                    for dp in sum.data_points() {
                        let attrs: Vec<KeyValue> = dp.attributes().cloned().collect();
                        points.push((
                            attribute(&attrs, TENANT_ATTRIBUTE).unwrap_or_default(),
                            attribute(&attrs, "http.response.status_class").unwrap_or_default(),
                            dp.value(),
                        ));
                    }
                }
            }
        }
        points.sort();
        points
    }

    fn histogram_has_tenant(exporter: &InMemoryMetricExporter) -> bool {
        let Ok(batches) = exporter.get_finished_metrics() else {
            return false;
        };
        batches.iter().any(|rm| {
            rm.scope_metrics().any(|sm| {
                sm.metrics().any(|metric| {
                    let AggregatedMetrics::F64(MetricData::Histogram(hist)) = metric.data() else {
                        return false;
                    };
                    hist.data_points().any(|dp| {
                        dp.attributes()
                            .any(|kv| kv.key.as_str() == TENANT_ATTRIBUTE)
                    })
                })
            })
        })
    }

    async fn send(
        layer: ServerMetricsLayer,
        path: &str,
        security: Option<SecurityContext>,
        headers: &[(&str, &str)],
    ) -> R {
        let app = Router::new()
            .route("/ok", get(async || StatusCode::OK))
            .route("/boom", get(async || StatusCode::INTERNAL_SERVER_ERROR))
            .layer(layer);
        let mut req = Request::builder().uri(path);
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        if let Some(security) = security {
            req = req.extension(security);
        }
        app.oneshot(req.body(Body::empty())?).await?;
        Ok(())
    }

    fn tenant(id: u128) -> String {
        uuid::Uuid::from_u128(id).to_string()
    }

    #[tokio::test]
    async fn each_tenant_counts_only_its_own_requests() -> R {
        let (provider, exporter) = test_provider();
        let layer = ServerMetricsLayer::with_meter(&provider.meter("test"));

        send(layer.clone(), "/ok", Some(tenant_context(0xA)?), &[]).await?;
        send(layer.clone(), "/ok", Some(tenant_context(0xA)?), &[]).await?;
        send(layer.clone(), "/boom", Some(tenant_context(0xA)?), &[]).await?;
        send(layer, "/ok", Some(tenant_context(0xB)?), &[]).await?;

        provider.force_flush()?;
        assert_eq!(
            tenant_points(&exporter),
            vec![
                (tenant(0xA), "2xx".to_owned(), 2),
                (tenant(0xA), "5xx".to_owned(), 1),
                (tenant(0xB), "2xx".to_owned(), 1),
            ],
            "requests of one tenant must never count in the series of another"
        );
        Ok(())
    }

    #[tokio::test]
    async fn the_duration_histogram_never_carries_the_tenant() -> R {
        let (provider, exporter) = test_provider();
        let layer = ServerMetricsLayer::with_meter(&provider.meter("test"));

        send(layer, "/ok", Some(tenant_context(0xA)?), &[]).await?;

        provider.force_flush()?;
        assert!(
            find_duration_point(&exporter, &[("http.route", "/ok")]).is_some(),
            "the request should still be timed"
        );
        assert!(
            !histogram_has_tenant(&exporter),
            "tenant x route x buckets would pass the cardinality limit"
        );
        Ok(())
    }

    #[tokio::test]
    async fn no_tenant_count_without_an_authenticated_tenant() -> R {
        let cases: [(&str, Option<SecurityContext>); 3] = [
            ("no security context", None),
            ("anonymous context", Some(SecurityContext::anonymous())),
            ("nil tenant", Some(tenant_context(0)?)),
        ];
        for (case, security) in cases {
            let (provider, exporter) = test_provider();
            let layer = ServerMetricsLayer::with_meter(&provider.meter("test"));

            send(layer, "/ok", security, &[]).await?;

            provider.force_flush()?;
            assert_eq!(tenant_points(&exporter), vec![], "case: {case}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn the_tenant_count_ignores_request_headers_and_host() -> R {
        let spoofed = tenant(0xB);
        let headers = [
            ("host", "tenant-b.example.com"),
            ("x-gateway-tenant", spoofed.as_str()),
            ("x-tenant-id", spoofed.as_str()),
        ];

        let (provider, exporter) = test_provider();
        let layer = ServerMetricsLayer::with_meter(&provider.meter("test"));
        send(layer.clone(), "/ok", None, &headers).await?;
        send(layer, "/ok", Some(tenant_context(0xA)?), &headers).await?;

        provider.force_flush()?;
        assert_eq!(
            tenant_points(&exporter),
            vec![(tenant(0xA), "2xx".to_owned(), 1)],
            "only the security context may name the tenant"
        );
        Ok(())
    }

    #[test]
    fn status_class_groups_by_hundreds() {
        let cases = [
            (200, "2xx"),
            (304, "3xx"),
            (404, "4xx"),
            (503, "5xx"),
            (101, "1xx"),
        ];
        for (code, expected) in cases {
            let status = axum::http::StatusCode::from_u16(code).ok();
            assert_eq!(status.map(status_class), Some(expected), "status {code}");
        }
    }

    #[test]
    fn normalize_method_caps_unknown() {
        assert_eq!(normalize_method(&axum::http::Method::GET), "GET");
        let custom = axum::http::Method::from_bytes(b"PROPFIND").ok();
        assert_eq!(
            custom.as_ref().map(normalize_method),
            Some("_OTHER"),
            "unknown verbs must collapse to _OTHER"
        );
    }
}
