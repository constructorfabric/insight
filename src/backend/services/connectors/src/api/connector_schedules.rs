mod body;
mod error;
mod routes;

use std::sync::Arc;

use axum::extract::{Extension, Path};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, body::Bytes};
use insight_audit::Action;
use serde_json::{Value, json};
use toolkit::api::OpenApiRegistry;
use toolkit_security::SecurityContext;

use super::connector_instances::{Store, instance_status};
use super::{AppState, require_admin};
use crate::domain::connector_catalog::ConnectorCatalog;
use crate::domain::connector_instances::store::ConnectorStore;
use crate::domain::connector_schedules::{self as domain, Change, Instance, Revision, Tenant};
use domain::dto::{ScheduleResponse, SuspensionRequest};
use error::{ScheduleError, admin_only, domain_error, no_tenant};

pub(super) fn register(router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    routes::register(router, openapi)
}

async fn get(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(catalog): Extension<Arc<ConnectorCatalog>>,
    Extension(store): Extension<Store>,
    headers: HeaderMap,
    Path((connector, source_id)): Path<(String, String)>,
) -> Result<Response, ScheduleError> {
    require_admin(&state, &headers, admin_only).await?;
    let tenant = tenant(&ctx)?;
    let instance = Instance::parse(&connector, &source_id)
        .map_err(|problem| error::invalid(&problem.field, problem.problem))?;
    let response = domain::get(
        &state.db,
        state.schedule_db_timeout,
        &state.ch,
        &state.cluster,
        tenant,
        &instance,
    )
    .await
    .map_err(|error| domain_error(&instance, error))?;
    let response = with_status(
        &state,
        &catalog,
        store.as_deref(),
        &ctx,
        &instance,
        response,
    )
    .await;
    Ok(reply(response))
}

async fn put(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(catalog): Extension<Arc<ConnectorCatalog>>,
    Extension(store): Extension<Store>,
    headers: HeaderMap,
    Path((connector, source_id)): Path<(String, String)>,
    request: Result<Bytes, axum::extract::rejection::BytesRejection>,
) -> Result<Response, ScheduleError> {
    require_admin(&state, &headers, admin_only).await?;
    let tenant = tenant(&ctx)?;
    let instance = Instance::parse(&connector, &source_id)
        .map_err(|problem| error::invalid(&problem.field, problem.problem))?;
    let request = request.map_err(|_| {
        error::invalid(
            "body",
            "request body exceeds the size limit or could not be read",
        )
    })?;
    let crons = body::validated(&headers, &request)?;
    let revision = if_match(&headers).map_err(|error| domain_error(&instance, error))?;
    let response = domain::save(
        &state,
        tenant,
        &instance,
        revision,
        Change::Put(crons),
        ctx.subject_id(),
    )
    .await
    .map_err(|error| domain_error(&instance, error))?;
    let crons = response
        .requested
        .as_ref()
        .map(|requested| &requested.crons);
    audit(
        &state,
        &ctx,
        &headers,
        Action::ScheduleSaved,
        &response,
        json!({"crons": crons}),
    );
    let response = with_status(
        &state,
        &catalog,
        store.as_deref(),
        &ctx,
        &instance,
        response,
    )
    .await;
    Ok(reply(response))
}

async fn patch(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(catalog): Extension<Arc<ConnectorCatalog>>,
    Extension(store): Extension<Store>,
    headers: HeaderMap,
    Path((connector, source_id)): Path<(String, String)>,
    request: Result<
        Json<domain::resources::ResourcePatch>,
        axum::extract::rejection::JsonRejection,
    >,
) -> Result<Response, ScheduleError> {
    require_admin(&state, &headers, admin_only).await?;
    let tenant = tenant(&ctx)?;
    let instance = Instance::parse(&connector, &source_id)
        .map_err(|problem| error::invalid(&problem.field, problem.problem))?;
    body::require_json(&headers)?;
    let Json(resources) = request.map_err(|error| error::invalid("body", error.body_text()))?;
    resources
        .validate()
        .map_err(|problem| error::invalid(&problem.field, problem.problem))?;
    let revision = if_match(&headers).map_err(|error| domain_error(&instance, error))?;
    let response = domain::save(
        &state,
        tenant,
        &instance,
        revision,
        Change::Resources(resources),
        ctx.subject_id(),
    )
    .await
    .map_err(|error| match error {
        domain::Error::LockBusy => {
            error::busy("The resource settings did not change because Insight is busy. Try again.")
        }
        error => domain_error(&instance, error),
    })?;
    audit(
        &state,
        &ctx,
        &headers,
        Action::ScheduleResourcesSaved,
        &response,
        json!({"resources": response.resources.requested}),
    );
    let response = with_status(
        &state,
        &catalog,
        store.as_deref(),
        &ctx,
        &instance,
        response,
    )
    .await;
    Ok(reply(response))
}

async fn delete(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(catalog): Extension<Arc<ConnectorCatalog>>,
    Extension(store): Extension<Store>,
    headers: HeaderMap,
    Path((connector, source_id)): Path<(String, String)>,
) -> Result<Response, ScheduleError> {
    require_admin(&state, &headers, admin_only).await?;
    let tenant = tenant(&ctx)?;
    let instance = Instance::parse(&connector, &source_id)
        .map_err(|problem| error::invalid(&problem.field, problem.problem))?;
    let revision = if_match(&headers).map_err(|error| domain_error(&instance, error))?;
    let response = domain::save(
        &state,
        tenant,
        &instance,
        revision,
        Change::Delete,
        ctx.subject_id(),
    )
    .await
    .map_err(|error| domain_error(&instance, error))?;
    audit(
        &state,
        &ctx,
        &headers,
        Action::ScheduleDeleted,
        &response,
        json!({}),
    );
    let response = with_status(
        &state,
        &catalog,
        store.as_deref(),
        &ctx,
        &instance,
        response,
    )
    .await;
    Ok(reply(response))
}

async fn put_suspension(
    Extension(state): Extension<Arc<AppState>>,
    Extension(ctx): Extension<SecurityContext>,
    Extension(catalog): Extension<Arc<ConnectorCatalog>>,
    Extension(store): Extension<Store>,
    headers: HeaderMap,
    Path((connector, source_id)): Path<(String, String)>,
    request: Result<Json<SuspensionRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Response, ScheduleError> {
    require_admin(&state, &headers, admin_only).await?;
    let tenant = tenant(&ctx)?;
    let instance = Instance::parse(&connector, &source_id)
        .map_err(|problem| error::invalid(&problem.field, problem.problem))?;
    body::require_json(&headers)?;
    let Json(request) = request.map_err(|error| error::invalid("body", error.body_text()))?;
    let etag = suspension_if_match(&headers).map_err(|error| domain_error(&instance, error))?;
    let response = domain::set_suspension(
        &state,
        tenant,
        &instance,
        request.suspended,
        etag,
        ctx.subject_id(),
    )
    .await
    .map_err(|error| domain_error(&instance, error))?;
    let pending = response
        .suspension
        .as_ref()
        .is_some_and(|pause| pause.pending);
    audit(
        &state,
        &ctx,
        &headers,
        Action::ScheduleSuspensionSaved,
        &response,
        json!({"suspended": request.suspended, "pending": pending}),
    );
    let response = with_status(
        &state,
        &catalog,
        store.as_deref(),
        &ctx,
        &instance,
        response,
    )
    .await;
    let status = if pending {
        StatusCode::ACCEPTED
    } else {
        StatusCode::OK
    };
    Ok((status, reply(response)).into_response())
}

fn audit(
    state: &AppState,
    ctx: &SecurityContext,
    headers: &HeaderMap,
    action: Action,
    response: &ScheduleResponse,
    mut details: Value,
) {
    details["revision"] = json!(response.revision);
    super::audit_instance(
        state,
        ctx,
        headers,
        action,
        (&response.connector, &response.source_id),
        details,
    );
}

fn tenant(ctx: &SecurityContext) -> Result<Tenant, ScheduleError> {
    Tenant::parse(ctx.subject_tenant_id()).ok_or_else(|| no_tenant().into())
}

fn if_match(headers: &HeaderMap) -> Result<Revision, domain::Error> {
    let mut values = headers.get_all(header::IF_MATCH).iter();
    let raw = values
        .next()
        .map(|value| value.to_str().map_err(|_| domain::Error::InvalidMatch))
        .transpose()?;
    if values.next().is_some() {
        return Err(domain::Error::InvalidMatch);
    }
    Revision::parse(raw)
}

fn suspension_if_match(headers: &HeaderMap) -> Result<String, domain::Error> {
    let mut values = headers.get_all(header::IF_MATCH).iter();
    let raw = values
        .next()
        .ok_or(domain::Error::MissingMatch)?
        .to_str()
        .map_err(|_| domain::Error::InvalidSuspensionMatch)?;
    let tag = raw
        .strip_prefix("\"suspend-")
        .and_then(|tag| tag.strip_suffix('"'));
    if values.next().is_some()
        || !tag.is_some_and(|tag| {
            !tag.is_empty() && tag.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return Err(domain::Error::InvalidSuspensionMatch);
    }
    Ok(raw.to_owned())
}

async fn with_status(
    state: &AppState,
    catalog: &ConnectorCatalog,
    store: Option<&dyn ConnectorStore>,
    ctx: &SecurityContext,
    instance: &Instance,
    mut response: ScheduleResponse,
) -> ScheduleResponse {
    let decision = instance_status(state, catalog, store, ctx, instance)
        .await
        .ok()
        .flatten();
    response.instance_status = decision.as_ref().map(|decision| decision.status.clone());
    response.actions = decision.map(|decision| decision.actions);
    response
}

fn reply(response: ScheduleResponse) -> Response {
    (
        [(header::ETAG, format!("\"{}\"", response.revision))],
        Json(response),
    )
        .into_response()
}

#[cfg(test)]
mod live_tests;
#[cfg(test)]
mod support;
#[cfg(test)]
mod tests;
