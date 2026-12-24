use std::any::Any;
use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Extension, Path};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use insight_audit::Action;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use toolkit::api::operation_builder::OperationSpec;
use toolkit::api::{
    OpenApiRegistry, OperationBuilder, ParamSpec, ResponseHeaderSpec, ResponseHeaderType,
};
use toolkit_canonical_errors::{CanonicalError, Http};
use toolkit_security::SecurityContext;
use utoipa::openapi::RefOr;
use utoipa::openapi::schema::Schema;

use super::error::ConnectorInstanceError;
use super::{ADMIN_ONLY, AppState, audit_instance, require_admin, require_owner};
use crate::domain::connector_catalog::ConnectorCatalog;
use crate::domain::connector_health::ConnectorSummary;
use crate::domain::connector_instances::dto::{
    ConnectorInstance, CreateRequest, InstanceList, PatchRequest,
};
use crate::domain::connector_instances::store::ConnectorStore;
use crate::domain::connector_instances::{self, Caller, Error, InstanceStatus, Revision, Update};
use crate::domain::connector_schedules::{Instance, Tenant};
use crate::domain::connector_status::Decision;

const LIST: &str = "/v1/connectors";
const ONE: &str = "/v1/connectors/{connector}/{source_id}";
const IF_MATCH: &str = "If-Match";
const JSON: &str = "application/json";
const MERGE_PATCH: &str = "application/merge-patch+json";

pub(crate) type Store = Option<Arc<dyn ConnectorStore>>;

pub(super) fn register(mut router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    router = OperationBuilder::get(LIST)
        .operation_id("connectors_api.instances.list")
        .summary("Connector instances of the caller's tenant (admin)")
        .authenticated()
        .no_license_required()
        .json_response_with_schema::<InstanceList>(
            openapi,
            StatusCode::OK,
            "The instances of the tenant, with their state",
        )
        .standard_errors(openapi)
        .error_503(openapi)
        .handler(list)
        .register(router, openapi);

    router = OperationBuilder::post(LIST)
        .operation_id("connectors_api.instances.create")
        .summary("Add a connector instance to the caller's tenant (owner)")
        .authenticated()
        .no_license_required()
        .json_request::<CreateRequest>(openapi, "The connector, its display name and its fields. A name that another instance of the connector in the tenant uses gets 409, without regard to letter case. The name of an instance that an operator manages does not count.")
        .json_response_with_schema::<ConnectorInstance>(
            openapi,
            StatusCode::CREATED,
            "The instance is saved. The service submits a reconcile run. If the submission does not succeed, the next scheduled reconcile run applies the change.",
        )
        .response_header(etag())
        .standard_errors(openapi)
        .error_503(openapi)
        .problem_response(
            openapi,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Content-Type application/json required",
        )
        .handler(create)
        .register(router, openapi);

    register_instance(router, openapi)
}

fn register_instance(mut router: Router, openapi: &dyn OpenApiRegistry) -> Router {
    router = OperationBuilder::get(ONE)
        .operation_id("connectors_api.instances.get")
        .summary("One connector instance of the caller's tenant (admin)")
        .authenticated()
        .no_license_required()
        .path_param("connector", "Connector name")
        .path_param("source_id", "Connector instance source id")
        .json_response_with_schema::<ConnectorInstance>(openapi, StatusCode::OK, "The instance")
        .response_header(etag())
        .standard_errors(openapi)
        .error_503(openapi)
        .handler(get)
        .register(router, openapi);

    router = OperationBuilder::patch(ONE)
        .operation_id("connectors_api.instances.update")
        .summary("Change the display name or the fields of a connector instance (owner)")
        .authenticated()
        .no_license_required()
        .path_param("connector", "Connector name")
        .path_param("source_id", "Connector instance source id")
        .param(if_match())
        .json_request::<PatchRequest>(
            openapi,
            "A JSON merge patch. A null value in `fields` clears an optional key. A null required key or a null `display_name` gets 400. A patch without `display_name` keeps the name. A name that another instance of the connector in the tenant uses gets 409, without regard to letter case. The name of an instance that an operator manages does not count.",
        )
        .json_response_with_schema::<ConnectorInstance>(
            openapi,
            StatusCode::OK,
            "The instance is saved. The service submits a reconcile run. If the submission does not succeed, the next scheduled reconcile run applies the change.",
        )
        .response_header(etag())
        .standard_errors(openapi)
        .error_503(openapi)
        .problem_response(
            openapi,
            StatusCode::PRECONDITION_FAILED,
            "If-Match is stale",
        )
        .problem_response(
            openapi,
            StatusCode::PRECONDITION_REQUIRED,
            "If-Match required",
        )
        .problem_response(
            openapi,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Content-Type application/merge-patch+json required",
        )
        .handler(update)
        .register(router, &MergePatchBody(openapi));

    OperationBuilder::delete(ONE)
        .operation_id("connectors_api.instances.delete")
        .summary("Delete a connector instance; its loaded data stays (owner)")
        .authenticated()
        .no_license_required()
        .path_param("connector", "Connector name")
        .path_param("source_id", "Connector instance source id")
        .param(if_match())
        .no_content_response(
            StatusCode::NO_CONTENT,
            "The Secret is deleted. The service submits a reconcile run. If the submission does not succeed, the next scheduled reconcile run applies the change.",
        )
        .standard_errors(openapi)
        .error_503(openapi)
        .problem_response(
            openapi,
            StatusCode::PRECONDITION_FAILED,
            "If-Match is stale",
        )
        .problem_response(
            openapi,
            StatusCode::PRECONDITION_REQUIRED,
            "If-Match required",
        )
        .handler(delete)
        .register(router, openapi)
}

// WORKAROUND: `json_request` always declares `application/json` as the media
// type of the body.
struct MergePatchBody<'a>(&'a dyn OpenApiRegistry);

impl OpenApiRegistry for MergePatchBody<'_> {
    fn register_operation(&self, spec: &OperationSpec) {
        let mut spec = spec.clone();
        if let Some(body) = spec.request_body.as_mut() {
            body.content_type = MERGE_PATCH;
        }
        self.0.register_operation(&spec);
    }

    fn ensure_schema_raw(&self, name: &str, schemas: Vec<(String, RefOr<Schema>)>) -> String {
        self.0.ensure_schema_raw(name, schemas)
    }

    fn as_any(&self) -> &dyn Any {
        self.0.as_any()
    }
}

fn etag() -> ResponseHeaderSpec {
    ResponseHeaderSpec::new(
        "ETag",
        "The quoted Secret resourceVersion of the instance",
        ResponseHeaderType::String,
    )
}

fn if_match() -> ParamSpec {
    ParamSpec::header(IF_MATCH)
        .required(true)
        .description("The ETag of the instance, as GET or the last write served it")
}

async fn list(
    Extension(state): Extension<Arc<AppState>>,
    Extension(catalog): Extension<Arc<ConnectorCatalog>>,
    Extension(store): Extension<Store>,
    Extension(ctx): Extension<SecurityContext>,
    headers: HeaderMap,
) -> Result<Json<InstanceList>, CanonicalError> {
    require_admin(&state, &headers, admin_only).await?;
    let caller = caller(&state, &catalog, store.as_deref(), &ctx)?;
    let instances = connector_instances::list(&caller)
        .await
        .map_err(domain_error)?;
    Ok(Json(InstanceList { instances }))
}

async fn create(
    Extension(state): Extension<Arc<AppState>>,
    Extension(catalog): Extension<Arc<ConnectorCatalog>>,
    Extension(store): Extension<Store>,
    Extension(ctx): Extension<SecurityContext>,
    headers: HeaderMap,
    body: Result<Json<Map<String, Value>>, JsonRejection>,
) -> Result<Response, CanonicalError> {
    require_owner(&state, &ctx, &headers, owner_only).await?;
    let request: CreateRequest = object(body)?;
    let keys: Vec<String> = request.fields.keys().cloned().collect();
    let caller = caller(&state, &catalog, store.as_deref(), &ctx)?;
    let instance = connector_instances::create(&caller, request)
        .await
        .map_err(domain_error)?;
    audit_instance(
        &state,
        &ctx,
        &headers,
        Action::ConnectorInstanceCreated,
        (&instance.connector, &instance.source_id),
        json!({"revision": instance.revision, "fields": keys}),
    );
    Ok(tagged(StatusCode::CREATED, instance))
}

async fn get(
    Extension(state): Extension<Arc<AppState>>,
    Extension(catalog): Extension<Arc<ConnectorCatalog>>,
    Extension(store): Extension<Store>,
    Extension(ctx): Extension<SecurityContext>,
    headers: HeaderMap,
    Path((connector, source_id)): Path<(String, String)>,
) -> Result<Response, CanonicalError> {
    require_admin(&state, &headers, admin_only).await?;
    let instance = path_instance(&connector, &source_id)?;
    let caller = caller(&state, &catalog, store.as_deref(), &ctx)?;
    let found = connector_instances::get(&caller, &instance)
        .await
        .map_err(domain_error)?;
    Ok(tagged(StatusCode::OK, found))
}

async fn update(
    Extension(state): Extension<Arc<AppState>>,
    Extension(catalog): Extension<Arc<ConnectorCatalog>>,
    Extension(store): Extension<Store>,
    Extension(ctx): Extension<SecurityContext>,
    headers: HeaderMap,
    Path((connector, source_id)): Path<(String, String)>,
    body: Result<Json<Map<String, Value>>, JsonRejection>,
) -> Result<Response, CanonicalError> {
    require_owner(&state, &ctx, &headers, owner_only).await?;
    let instance = path_instance(&connector, &source_id)?;
    let revision = if_match_revision(&headers)?;
    require_media_type(&headers, MERGE_PATCH)?;
    let patch: PatchRequest = object(body)?;
    let keys: Vec<String> = patch.fields.keys().cloned().collect();
    let renamed = patch.display_name.is_some();
    let caller = caller(&state, &catalog, store.as_deref(), &ctx)?;
    let saved = connector_instances::update(&caller, &instance, &revision, patch)
        .await
        .map_err(domain_error)?;
    let changed = match saved {
        Update::Written(changed) => changed,
        Update::Unchanged(current) => return Ok(tagged(StatusCode::OK, current)),
    };
    audit_instance(
        &state,
        &ctx,
        &headers,
        Action::ConnectorInstanceUpdated,
        (instance.connector(), instance.source_id()),
        json!({"revision": changed.revision, "renamed": renamed, "fields": keys}),
    );
    Ok(tagged(StatusCode::OK, changed))
}

async fn delete(
    Extension(state): Extension<Arc<AppState>>,
    Extension(catalog): Extension<Arc<ConnectorCatalog>>,
    Extension(store): Extension<Store>,
    Extension(ctx): Extension<SecurityContext>,
    headers: HeaderMap,
    Path((connector, source_id)): Path<(String, String)>,
) -> Result<StatusCode, CanonicalError> {
    require_owner(&state, &ctx, &headers, owner_only).await?;
    let instance = path_instance(&connector, &source_id)?;
    let revision = if_match_revision(&headers)?;
    let caller = caller(&state, &catalog, store.as_deref(), &ctx)?;
    connector_instances::delete(&caller, &instance, &revision)
        .await
        .map_err(domain_error)?;
    audit_instance(
        &state,
        &ctx,
        &headers,
        Action::ConnectorInstanceDeleted,
        (instance.connector(), instance.source_id()),
        json!({}),
    );
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug)]
pub(super) struct StatusUnread;

pub(super) async fn instance_rows(
    state: &AppState,
    catalog: &ConnectorCatalog,
    store: Option<&dyn ConnectorStore>,
    ctx: &SecurityContext,
    health: &[ConnectorSummary],
) -> Result<Vec<InstanceStatus>, StatusUnread> {
    let read = match caller(state, catalog, store, ctx) {
        Ok(caller) => connector_instances::statuses(&caller, health)
            .await
            .map_err(|error| error.to_string()),
        Err(error) => Err(format!("{error:?}")),
    };
    unread(read)
}

pub(super) async fn instance_status(
    state: &AppState,
    catalog: &ConnectorCatalog,
    store: Option<&dyn ConnectorStore>,
    ctx: &SecurityContext,
    instance: &Instance,
) -> Result<Option<Decision>, StatusUnread> {
    let read = match caller(state, catalog, store, ctx) {
        Ok(caller) => connector_instances::status(&caller, instance)
            .await
            .map_err(|error| error.to_string()),
        Err(error) => Err(format!("{error:?}")),
    };
    unread(read)
}

fn unread<T>(read: Result<T, String>) -> Result<T, StatusUnread> {
    read.map_err(|error| {
        tracing::warn!(%error, "Connector instance status read did not complete. The answer has no status.");
        StatusUnread
    })
}

fn caller<'a>(
    state: &'a AppState,
    catalog: &'a ConnectorCatalog,
    store: Option<&'a dyn ConnectorStore>,
    ctx: &SecurityContext,
) -> Result<Caller<'a>, CanonicalError> {
    let tenant = Tenant::parse(ctx.subject_tenant_id()).ok_or_else(|| {
        ConnectorInstanceError::permission_denied()
            .with_reason("the caller has no tenant")
            .create()
    })?;
    let ledger = state
        .ch
        .scoped(ctx)
        .map_err(|error| domain_error(Error::Ledger(error)))?;
    Ok(Caller {
        tenant,
        person: ctx.subject_id().to_string(),
        store,
        catalog,
        ledger,
        db: &state.db,
        cluster: &state.cluster,
        slots: &state.schedule_slots,
        status_slots: &state.status_slots,
    })
}

fn tagged(status: StatusCode, instance: ConnectorInstance) -> Response {
    let etag = instance
        .revision
        .clone()
        .map(|revision| Revision::new(revision).etag());
    let response = (status, Json(instance)).into_response();
    match etag {
        Some(etag) => ([(header::ETAG, etag)], response).into_response(),
        None => response,
    }
}

fn path_instance(connector: &str, source_id: &str) -> Result<Instance, CanonicalError> {
    Instance::parse(connector, source_id)
        .map_err(|problem| invalid(&problem.field, &problem.problem))
}

fn if_match_revision(headers: &HeaderMap) -> Result<Revision, CanonicalError> {
    let Some(raw) = headers.get(IF_MATCH) else {
        return Err(ConnectorInstanceError::failed_precondition()
            .with_precondition_violation(
                IF_MATCH,
                "Send the ETag of the instance in If-Match.",
                "REQUIRED",
            )
            .with_override(Http::status_code(428))
            .create());
    };
    raw.to_str()
        .ok()
        .and_then(Revision::from_if_match)
        .ok_or_else(|| invalid(IF_MATCH, "Send one quoted ETag, as the service served it."))
}

fn object<T: DeserializeOwned>(
    body: Result<Json<Map<String, Value>>, JsonRejection>,
) -> Result<T, CanonicalError> {
    let Json(object) = body.map_err(|error| match error {
        JsonRejection::MissingJsonContentType(_) => unsupported_media_type(JSON),
        _ => invalid_body(),
    })?;
    serde_json::from_value(Value::Object(object)).map_err(|_| invalid_body())
}

fn require_media_type(headers: &HeaderMap, media_type: &str) -> Result<(), CanonicalError> {
    let sent = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(str::trim);
    if sent.is_some_and(|sent| sent.eq_ignore_ascii_case(media_type)) {
        return Ok(());
    }
    Err(unsupported_media_type(media_type))
}

fn unsupported_media_type(media_type: &str) -> CanonicalError {
    ConnectorInstanceError::invalid_argument()
        .with_field_violation(
            "Content-Type",
            format!("Send a body of type {media_type}."),
            "INVALID",
        )
        .with_override(Http::status_code(415))
        .create()
}

fn invalid_body() -> CanonicalError {
    invalid(
        "body",
        "Send a JSON object with only the keys of this operation.",
    )
}

fn invalid(field: &str, problem: &str) -> CanonicalError {
    ConnectorInstanceError::invalid_argument()
        .with_field_violation(field, problem, "INVALID")
        .create()
}

fn admin_only() -> CanonicalError {
    ConnectorInstanceError::permission_denied()
        .with_reason(ADMIN_ONLY)
        .create()
}

fn owner_only() -> CanonicalError {
    let mut denied = ConnectorInstanceError::permission_denied()
        .with_reason("owner_role_required")
        .create();
    // WORKAROUND: the builder of a permission error takes no detail.
    if let CanonicalError::PermissionDenied { detail, .. } = &mut denied {
        "Only an owner can add, change or remove a connector.".clone_into(detail);
    }
    denied
}

fn domain_error(error: Error) -> CanonicalError {
    match error {
        Error::NotFound => ConnectorInstanceError::not_found(error.to_string())
            .with_resource("connector instance")
            .create(),
        Error::Invalid(violations) => {
            let mut violations = violations.into_iter();
            let Some(first) = violations.next() else {
                return invalid("body", "The request has problems.");
            };
            violations
                .fold(
                    ConnectorInstanceError::invalid_argument().with_field_violation(
                        first.field,
                        first.problem,
                        "INVALID",
                    ),
                    |builder, violation| {
                        builder.with_field_violation(violation.field, violation.problem, "INVALID")
                    },
                )
                .create()
        }
        Error::Conflict(conflict) => ConnectorInstanceError::failed_precondition()
            .with_precondition_violation(
                "connector instance",
                conflict.to_string(),
                conflict.code(),
            )
            .with_override(Http::status_code(409))
            .create(),
        Error::Stale => ConnectorInstanceError::failed_precondition()
            .with_precondition_violation(IF_MATCH, error.to_string(), "STALE")
            .with_override(Http::status_code(412))
            .create(),
        Error::Unavailable | Error::Busy => CanonicalError::service_unavailable()
            .with_detail(error.to_string())
            .create(),
        Error::Store(error) => {
            tracing::error!(%error, "Connector Secret store request did not complete.");
            unavailable()
        }
        Error::StoreRefused(error) => {
            tracing::error!(%error, "Connector Secret store refused the request. The service does not retry it.");
            CanonicalError::internal(
                "The cluster refused the change. Ask an operator to examine the log of the connectors service.",
            )
            .create()
        }
        Error::Ledger(error) => {
            if let Some(refusal) = super::error::quota_refusal("connector instances", &error) {
                return refusal;
            }
            tracing::error!(%error, "Connector health read for the instance list did not complete.");
            unavailable()
        }
        Error::Pauses(error) => {
            tracing::error!(%error, "Schedule pause read for the instance list did not complete.");
            unavailable()
        }
    }
}

fn unavailable() -> CanonicalError {
    CanonicalError::service_unavailable()
        .with_detail("The connector instances cannot be read or written now. Try again later.")
        .create()
}

#[cfg(test)]
mod tests;
