use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use toolkit::api::OpenApiRegistryImpl;
use toolkit::bootstrap::AppConfig;
use tower::ServiceExt as _;

const UNROUTED: StatusCode = StatusCode::IM_A_TEAPOT;

fn shipped_config() -> AppConfig {
    insight_v3_core::run_as_second_gear();
    serde_yaml::from_str(include_str!("../config/insight.yaml"))
        .unwrap_or_else(|error| panic!("the shipped config parses: {error}"))
}

fn both_gears(v3_prefix: &str) -> (Router, OpenApiRegistryImpl) {
    let openapi = OpenApiRegistryImpl::new();
    let router = crate::api::build_operations(Router::new(), &openapi);
    let router = insight_v3_core::test_support::offline_routes(v3_prefix, router, &openapi)
        .unwrap_or_else(|error| panic!("the v3 routes build: {error}"))
        .fallback(|| async { UNROUTED });
    (router, openapi)
}

async fn status(router: &Router, path: &str) -> StatusCode {
    let request = Request::builder()
        .uri(path)
        .body(Body::empty())
        .unwrap_or_else(|error| panic!("request: {error}"));
    router
        .clone()
        .oneshot(request)
        .await
        .unwrap_or_else(|error| match error {})
        .status()
}

#[test]
fn the_shipped_config_keeps_the_v3_gear_off() {
    let config = shipped_config();
    // An enabled gear with no store URLs fails the check, so passing means it is off.
    insight_v3_core::check_config(&config)
        .unwrap_or_else(|error| panic!("the v3 gear should be off: {error}"));
}

#[test]
fn the_shipped_config_mounts_v3_under_v3_once_enabled() {
    let mut config = shipped_config();
    let section = config
        .gears
        .get_mut("insight-v3-core")
        .and_then(|gear| gear.get_mut("config"))
        .and_then(serde_json::Value::as_object_mut)
        .unwrap_or_else(|| panic!("the shipped config has the v3 section"));
    assert_eq!(section.get("route_prefix"), Some(&"/v3".into()));
    section.insert("enabled".to_owned(), true.into());

    assert!(insight_v3_core::check_config(&config).is_err());
}

#[test]
fn an_enabled_v3_gear_without_a_prefix_fails_the_check() {
    let mut config = shipped_config();
    let section = config
        .gears
        .get_mut("insight-v3-core")
        .and_then(|gear| gear.get_mut("config"))
        .and_then(serde_json::Value::as_object_mut)
        .unwrap_or_else(|| panic!("the shipped config has the v3 section"));
    section.insert("enabled".to_owned(), true.into());
    section.insert("route_prefix".to_owned(), "".into());

    let refused = insight_v3_core::check_config(&config)
        .err()
        .unwrap_or_else(|| panic!("the check should refuse an empty prefix"));
    assert!(refused.to_string().contains("route_prefix"), "{refused}");
}

#[test]
fn an_absent_v3_section_keeps_the_gear_off_in_analytics() {
    let mut config = shipped_config();
    config.gears.remove("insight-v3-core");

    insight_v3_core::check_config(&config)
        .unwrap_or_else(|error| panic!("an absent section should mean off: {error}"));
}

#[tokio::test]
async fn both_route_tables_fit_one_router_with_v3_under_its_prefix() {
    let (router, openapi) = both_gears("/v3");

    let document = openapi
        .build_openapi(&toolkit::api::OpenApiInfo::default())
        .unwrap_or_else(|error| panic!("the merged document builds: {error}"));
    let paths: Vec<&String> = document.paths.paths.keys().collect();
    assert!(paths.iter().any(|path| *path == "/v1/metrics"));
    assert!(paths.iter().any(|path| *path == "/v3/v1/metrics"));
    assert!(paths.iter().any(|path| *path == "/v3/v1/raw-data"));

    assert_ne!(status(&router, "/v1/metrics").await, UNROUTED);
    assert_ne!(status(&router, "/v3/v1/metrics").await, UNROUTED);
    assert_ne!(status(&router, "/v3/v1/datasets").await, UNROUTED);
    assert_eq!(status(&router, "/v1/datasets").await, UNROUTED);
}

#[test]
fn without_the_prefix_the_v3_routes_collide_with_analytics() {
    let collided = std::panic::catch_unwind(|| both_gears(""));
    assert!(collided.is_err());
}
