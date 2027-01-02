use std::collections::BTreeSet;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use toolkit::api::OpenApiRegistryImpl;
use tower::ServiceExt as _;

use super::{IngestAdmission, offline_state, openapi_info, register_routes_under};

const UNROUTED: StatusCode = StatusCode::IM_A_TEAPOT;

fn operations(prefix: &str) -> (Router, BTreeSet<(String, String)>) {
    let openapi = OpenApiRegistryImpl::new();
    let state = offline_state().unwrap_or_else(|error| panic!("offline state: {error}"));
    let router = register_routes_under(
        prefix,
        Router::new(),
        &openapi,
        state,
        IngestAdmission::new(),
    )
    .fallback(|| async { UNROUTED });
    let document = openapi
        .build_openapi(&openapi_info())
        .unwrap_or_else(|error| panic!("the document builds: {error}"));
    let operations = document
        .paths
        .paths
        .iter()
        .flat_map(|(path, item)| {
            [
                ("GET", item.get.is_some()),
                ("POST", item.post.is_some()),
                ("PUT", item.put.is_some()),
                ("PATCH", item.patch.is_some()),
                ("DELETE", item.delete.is_some()),
            ]
            .into_iter()
            .filter(|(_, present)| *present)
            .map(|(method, _)| (method.to_owned(), path.clone()))
        })
        .collect();
    (router, operations)
}

fn concrete(path: &str) -> String {
    path.split('/')
        .map(|segment| {
            if segment.starts_with('{') {
                "x"
            } else {
                segment
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

async fn status(router: &Router, method: &str, path: &str) -> StatusCode {
    let request = Request::builder()
        .method(Method::from_bytes(method.as_bytes()).unwrap_or_else(|error| panic!("{error}")))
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
fn the_prefix_is_on_every_documented_path_and_on_nothing_else() {
    let (_, root) = operations("");
    let (_, nested) = operations("/v3");

    assert!(!root.is_empty());
    let expected: BTreeSet<_> = root
        .iter()
        .map(|(method, path)| (method.clone(), format!("/v3{path}")))
        .collect();
    assert_eq!(nested, expected);
}

#[tokio::test]
async fn a_nested_router_serves_every_operation_under_the_prefix_only() {
    let (_, root) = operations("");
    let (nested, _) = operations("/v3");

    for (method, path) in &root {
        let path = concrete(path);
        assert_ne!(
            status(&nested, method, &format!("/v3{path}")).await,
            UNROUTED,
            "{method} /v3{path} is not routed"
        );
        assert_eq!(
            status(&nested, method, &path).await,
            UNROUTED,
            "{method} {path} is routed outside the prefix"
        );
    }
}
