use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use axum::{Extension, Json, Router, routing::get};
use serde_json::json;
use toolkit::api::OpenApiRegistryImpl;
use tower::ServiceExt;

use crate::domain::connector_catalog::{ConnectorCatalog, load};

type R = Result<(), Box<dyn std::error::Error>>;

const ADMIN_ROLE: &str = "a4d11000-0000-4000-8000-000000000001";
const OTHER_ROLE: &str = "00000000-0000-4000-8000-000000000001";

async fn get_catalog(
    role: &'static str,
    catalog: Arc<ConnectorCatalog>,
) -> Result<Response, Box<dyn std::error::Error>> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let identity = Router::new().route(
        "/v1/me",
        get(move || async move { Json(json!({"roles": [{"role_id": role}]})) }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, identity).await });

    let state = Arc::new(super::super::admin_tests::state(&format!(
        "http://{address}"
    ))?);
    let app = super::super::build_operations(Router::new(), &OpenApiRegistryImpl::new())
        .layer(Extension(state))
        .layer(Extension(catalog));
    let request = Request::get("/v1/connector-catalog")
        .header(header::AUTHORIZATION, "Bearer example-token")
        .body(Body::empty())?;
    let response = app.oneshot(request).await;
    server.abort();
    Ok(response?)
}

#[tokio::test]
async fn the_catalog_is_refused_to_a_caller_without_the_admin_role() -> R {
    let response = get_catalog(OTHER_ROLE, Arc::new(load(true)?)).await?;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    Ok(())
}

#[tokio::test]
async fn an_admin_gets_the_catalog_the_service_holds() -> R {
    let catalog = Arc::new(load(false)?);
    let expected = serde_json::to_value(&*catalog)?;

    let response = get_catalog(ADMIN_ROLE, catalog).await?;

    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), usize::MAX).await?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body)?,
        expected
    );
    Ok(())
}
