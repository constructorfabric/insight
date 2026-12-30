use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Extension, Path, Query, RawQuery};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use chrono::SecondsFormat;
use insight_audit::{Action, Target};
use serde::{Deserialize, Serialize};
use toolkit::api::{OpenApiRegistry, OperationBuilder, ParamSpec};
use toolkit_canonical_errors::{CanonicalError, Http, resource_error};
use utoipa::ToSchema;

use super::audit::{Audit, DATASET};
use super::errors::ApiErrors;
use super::tags::tags_in;
use super::{AppState, data_write};
use crate::v3::domain::dataset_lifecycle::{Broken, DatasetChangeError, Removal};
use crate::v3::domain::dataset_records::PreviewError;
use crate::v3::domain::datasets::{Dataset, Refused};
use crate::v3::domain::definition::{DefinitionId, MAX_PAGE_LIMIT, Page};
use crate::v3::domain::kinds::dataset::state::DatasetState;
use crate::v3::domain::tags::TagError;
use crate::v3::domain::violation::Violation;
use crate::v3::store::dataset_tables::Record;
use crate::v3::store::dataset_tables::Tenant;

#[resource_error("gts.cf.insight.insight_v3_core.datasets.v1~")]
struct DatasetApiError;

impl ApiErrors for DatasetApiError {
    fn invalid_field(field: &str, detail: String) -> CanonicalError {
        Self::invalid_argument()
            .with_field_violation(field, detail, "INVALID")
            .create()
    }

    fn timed_out(detail: &str) -> CanonicalError {
        Self::deadline_exceeded(detail).create()
    }

    fn name_taken(name: &str) -> CanonicalError {
        Self::already_exists(format!("`{name}` is already taken"))
            .with_resource(name)
            .create()
    }
    fn missing(resource: &str, detail: String) -> CanonicalError {
        Self::not_found(detail).with_resource(resource).create()
    }

    fn oversized(field: &str, detail: &str) -> CanonicalError {
        Self::invalid_argument()
            .with_field_violation(field, detail, "TOO_LARGE")
            .create()
    }
}

/// What a reader is told about one dataset.
#[derive(Debug, Serialize, ToSchema)]
struct DatasetResponse {
    name: String,
    /// The declaration as it is stored.
    declaration: serde_json::Value,
}

/// One page of the datasets a reader may open.
#[derive(Debug, Serialize, ToSchema)]
struct DatasetNames {
    names: Vec<String>,
    /// Each of `names`, in the same order, as the catalogue draws its card.
    items: Vec<DatasetItem>,
    /// Every match, not the page - so a reader can say what is behind it.
    total: u64,
}

/// One dataset as the catalogue shows it.
#[derive(Debug, Serialize, ToSchema)]
struct DatasetItem {
    name: String,
    /// The declaration's title, or null when it has none.
    title: Option<String>,
    /// How many fields the declaration declares.
    fields: usize,
    /// When its row was last written, UTC to the millisecond.
    updated_at: String,
}

impl DatasetItem {
    fn of(dataset: &Dataset) -> Self {
        let declaration = &dataset.declaration;

        Self {
            name: dataset.name.as_str().to_owned(),
            title: declaration
                .get("title")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            fields: declaration
                .get("fields")
                .and_then(serde_json::Value::as_array)
                .map_or(0, Vec::len),
            updated_at: dataset
                .updated_at
                .to_rfc3339_opts(SecondsFormat::Millis, true),
        }
    }
}

#[derive(Debug, Serialize)]
struct DatasetRecords {
    records: Vec<Record>,
    total: u64,
    limit: u64,
}

#[derive(Debug, Deserialize)]
struct LookQuery {
    limit: Option<u64>,
    #[serde(default)]
    offset: u64,
    order_by: Option<String>,
    #[serde(default)]
    direction: Direction,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Direction {
    Asc,
    #[default]
    Desc,
}

/// Everything that would go with this dataset.
#[derive(Debug, Serialize, ToSchema)]
struct DatasetDependents {
    metrics: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Search {
    #[serde(default)]
    q: String,
    limit: Option<u64>,
    offset: Option<u64>,
}

fn query_param(name: &str, param_type: &str, description: &str) -> ParamSpec {
    ParamSpec::query(name)
        .description(description)
        .param_type(param_type)
}

pub(crate) fn register_routes(
    router: Router,
    openapi: &dyn OpenApiRegistry,
    state: &Arc<AppState>,
) -> Router {
    let name_param = ParamSpec::path("name").description("Dataset name");

    let put = OperationBuilder::put("/v1/datasets/{name}")
        .operation_id("insight_v3_core.datasets.put")
        .summary("Declare a dataset, or replace its declaration")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(name_param.clone())
        .json_request::<serde_json::Value>(openapi, "The declaration")
        .json_response(StatusCode::OK, "The stored declaration")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_409(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(put_dataset)
        .register(Router::new(), openapi)
        .layer(Extension(Arc::clone(state)));

    let get = OperationBuilder::get("/v1/datasets/{name}")
        .operation_id("insight_v3_core.datasets.get")
        .summary("Read a dataset's declaration")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(name_param.clone())
        .json_response(StatusCode::OK, "The stored declaration")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(get_dataset)
        .register(Router::new(), openapi)
        .layer(Extension(Arc::clone(state)));

    let delete = OperationBuilder::delete("/v1/datasets/{name}")
        .operation_id("insight_v3_core.datasets.delete")
        .summary("Take a dataset away, with the records it holds")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(name_param)
        .no_content_response(StatusCode::NO_CONTENT, "The dataset is gone")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_409(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(delete_dataset)
        .register(Router::new(), openapi)
        .layer(Extension(Arc::clone(state)));

    let list = OperationBuilder::get("/v1/datasets")
        .operation_id("insight_v3_core.datasets.list")
        .summary("List the datasets a reader may open, or the ones matching ?q=")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(query_param(
            "q",
            "string",
            "Text to look for in a name or in a declaration",
        ))
        .param(query_param(
            "limit",
            "integer",
            &format!("Page size, 1 to {MAX_PAGE_LIMIT}"),
        ))
        .param(query_param("offset", "integer", "Names to skip"))
        .json_response(
            StatusCode::OK,
            "One page of names, each with its title, field count and last change, and how many match",
        )
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(list_datasets)
        .register(Router::new(), openapi)
        .layer(Extension(Arc::clone(state)));

    register_reads(
        router.merge(put).merge(get).merge(delete).merge(list),
        openapi,
        state,
    )
}

async fn put_dataset(
    Extension(state): Extension<Arc<AppState>>,
    Path(name): Path<String>,
    auth: crate::v3::api::Authenticated,
    body: Result<Json<serde_json::Value>, JsonRejection>,
) -> Result<Response, CanonicalError> {
    let caller = data_writer(&state, &auth).await?;
    let Json(body) = body.map_err(|error| DatasetApiError::unreadable_body(&error))?;
    let name = DefinitionId::parse(&name).map_err(DatasetApiError::definition_error)?;
    tracing::info!(caller = %caller.person, dataset = name.as_str(), "declaring a dataset");

    let stored = state
        .of(caller.tenant)
        .dataset_lifecycle()
        .declare(&name, &body)
        .await
        .map_err(change_error)?;
    Audit::of_request(&state, &auth, caller).emit(
        Action::DatasetSaved,
        Target::new(DATASET, name.as_str()),
        serde_json::json!({}),
    );

    Ok(Json(DatasetResponse {
        name: name.as_str().to_owned(),
        declaration: stored,
    })
    .into_response())
}

async fn get_dataset(
    Extension(state): Extension<Arc<AppState>>,
    Path(name): Path<String>,
    auth: crate::v3::api::Authenticated,
) -> Result<Response, CanonicalError> {
    let caller = admin_only(&state, &auth).await?;
    let name = DefinitionId::parse(&name).map_err(DatasetApiError::definition_error)?;

    let held = state
        .of(caller.tenant)
        .datasets()
        .get(&name)
        .await
        .map_err(DatasetApiError::dataset_store_error)?
        .filter(|held| held.state == DatasetState::Ready);

    let Some(held) = held else {
        return Err(not_found(name.as_str()));
    };

    Ok(Json(DatasetResponse {
        name: held.name.as_str().to_owned(),
        declaration: held.declaration,
    })
    .into_response())
}

async fn delete_dataset(
    Extension(state): Extension<Arc<AppState>>,
    Path(name): Path<String>,
    auth: crate::v3::api::Authenticated,
) -> Result<Response, CanonicalError> {
    let caller = data_writer(&state, &auth).await?;
    let name = DefinitionId::parse(&name).map_err(DatasetApiError::definition_error)?;
    tracing::info!(caller = %caller.person, dataset = name.as_str(), "removing a dataset");

    match state
        .of(caller.tenant)
        .dataset_lifecycle()
        .remove(&name)
        .await
        .map_err(change_error)?
    {
        Removal::Removed => {
            Audit::of_request(&state, &auth, caller).emit(
                Action::DatasetDeleted,
                Target::new(DATASET, name.as_str()),
                serde_json::json!({}),
            );
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        Removal::AlreadyUnderWay => Ok(StatusCode::NO_CONTENT.into_response()),
    }
}

async fn list_datasets(
    Extension(state): Extension<Arc<AppState>>,
    auth: crate::v3::api::Authenticated,
    Query(search): Query<Search>,
    RawQuery(query): RawQuery,
) -> Result<Response, CanonicalError> {
    let caller = admin_only(&state, &auth).await?;
    if !tags_in(query.as_deref()).is_empty() {
        return Err(DatasetApiError::invalid_field(
            "tag",
            TagError::NotTagged("datasets").to_string(),
        ));
    }

    let page = Page::parse(search.limit, search.offset)
        .map_err(|error| DatasetApiError::invalid_field("limit", error.to_string()))?;

    let found = state
        .of(caller.tenant)
        .datasets()
        .page(search.q.trim(), page)
        .await
        .map_err(DatasetApiError::dataset_store_error)?;

    let items: Vec<DatasetItem> = found.datasets.iter().map(DatasetItem::of).collect();
    let names = items.iter().map(|item| item.name.clone()).collect();

    Ok(Json(DatasetNames {
        names,
        items,
        total: found.total,
    })
    .into_response())
}

fn register_reads(router: Router, openapi: &dyn OpenApiRegistry, state: &Arc<AppState>) -> Router {
    let name_param = ParamSpec::path("name").description("Dataset name");

    let records = OperationBuilder::get("/v1/datasets/{name}/records")
        .operation_id("insight_v3_core.datasets.records")
        .summary("One page of the records a dataset holds")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(name_param.clone())
        .param(query_param(
            "limit",
            "integer",
            "How many records this page holds, from 1 to the service's cap",
        ))
        .param(query_param("offset", "integer", "Records to skip"))
        .param(query_param(
            "order_by",
            "string",
            "A declared field, or `received_at`; absent means arrival order",
        ))
        .param(query_param(
            "direction",
            "string",
            "`asc` or `desc`; defaults to `desc`",
        ))
        .json_response(
            StatusCode::OK,
            "This page of records, and how many the dataset holds",
        )
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(dataset_records)
        .register(Router::new(), openapi)
        .layer(Extension(Arc::clone(state)));

    let dependents = OperationBuilder::get("/v1/datasets/{name}/dependents")
        .operation_id("insight_v3_core.datasets.dependents")
        .summary("Every metric that reads this dataset")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(name_param)
        .json_response(StatusCode::OK, "The metric names")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(dataset_dependents)
        .register(Router::new(), openapi)
        .layer(Extension(Arc::clone(state)));

    router.merge(records).merge(dependents)
}

async fn dataset_records(
    Extension(state): Extension<Arc<AppState>>,
    Path(name): Path<String>,
    Query(look): Query<LookQuery>,
    auth: crate::v3::api::Authenticated,
) -> Result<Response, CanonicalError> {
    let caller = admin_only(&state, &auth).await?;
    let name = DefinitionId::parse(&name).map_err(DatasetApiError::definition_error)?;

    let preview = state
        .of(caller.tenant)
        .dataset_records()
        .page(
            Tenant::from(caller.tenant),
            &name,
            &crate::v3::domain::dataset_records::Look {
                limit: look.limit,
                offset: look.offset,
                order_by: look.order_by,
                descending: matches!(look.direction, Direction::Desc),
            },
        )
        .await
        .map_err(preview_error)?;

    Ok(Json(DatasetRecords {
        records: preview.records,
        total: preview.total,
        limit: preview.limit,
    })
    .into_response())
}

async fn dataset_dependents(
    Extension(state): Extension<Arc<AppState>>,
    Path(name): Path<String>,
    auth: crate::v3::api::Authenticated,
) -> Result<Response, CanonicalError> {
    let caller = admin_only(&state, &auth).await?;
    let name = DefinitionId::parse(&name).map_err(DatasetApiError::definition_error)?;

    if crate::v3::domain::datasets::ready(state.of(caller.tenant).datasets(), name.as_str())
        .await
        .map_err(DatasetApiError::dataset_store_error)?
        .is_none()
    {
        return Err(not_found(name.as_str()));
    }

    let metrics = state
        .of(caller.tenant)
        .dataset_lifecycle()
        .dependents(&name)
        .await
        .map_err(change_error)?;

    Ok(Json(DatasetDependents { metrics }).into_response())
}

fn preview_error(error: PreviewError) -> CanonicalError {
    match error {
        PreviewError::NoSuchField { named, declared } => DatasetApiError::invalid_argument()
            .with_field_violation(
                "order_by",
                format!(
                    "`{named}` is not a field of this dataset; it declares {}",
                    declared.join(", ")
                ),
                "UNKNOWN",
            )
            .create(),
        PreviewError::PageSize { asked, cap } => DatasetApiError::invalid_argument()
            .with_field_violation(
                "limit",
                format!("a page holds 1 to {cap} records; {asked} were asked for"),
                "OUT_OF_RANGE",
            )
            .create(),
        PreviewError::NotReady(named) => not_found(&named),
        PreviewError::Store(source) => DatasetApiError::dataset_store_error(source),
        PreviewError::Table(source) => {
            tracing::error!(error = ?source, "a dataset's records could not be read");
            CanonicalError::internal("the dataset store did not answer").create()
        }
    }
}

async fn data_writer(
    state: &AppState,
    auth: &crate::v3::api::Authenticated,
) -> Result<crate::v3::domain::access::Caller, CanonicalError> {
    let admitted = data_write::admit_administrator(state, auth, not_admin).await?;

    data_write::require_data_write(&admitted, refused)
}

async fn admin_only(
    state: &AppState,
    auth: &crate::v3::api::Authenticated,
) -> Result<crate::v3::domain::access::Caller, CanonicalError> {
    crate::v3::api::require_admin(state, auth, not_admin).await
}

fn not_admin() -> CanonicalError {
    refused(crate::v3::api::ADMIN_ONLY)
}

fn refused(reason: &'static str) -> CanonicalError {
    DatasetApiError::permission_denied()
        .with_reason(reason)
        .create()
}

fn not_found(name: &str) -> CanonicalError {
    DatasetApiError::not_found(format!("dataset `{name}` was not found"))
        .with_resource(name)
        .create()
}

fn change_error(error: DatasetChangeError) -> CanonicalError {
    match error {
        DatasetChangeError::Invalid(violations) => invalid(&violations),
        DatasetChangeError::Unreadable(source) => {
            DatasetApiError::invalid_field("body", source.to_string())
        }
        DatasetChangeError::StillRead(readers) => DatasetApiError::failed_precondition()
            .with_precondition_violation(
                "name",
                format!("still read by {}", readers.join(", ")),
                "in_use",
            )
            .with_override(Http::status_code(StatusCode::CONFLICT.as_u16()))
            .create(),
        DatasetChangeError::WouldBreak(broken) => would_break(&broken),
        DatasetChangeError::Refused(Refused::Busy(operation)) => DatasetApiError::aborted(format!(
            "a {operation} of this dataset is already under way"
        ))
        .with_reason("OPERATION_UNDER_WAY")
        .create(),
        DatasetChangeError::NotFound | DatasetChangeError::Refused(Refused::Gone) => {
            not_found("the dataset asked for")
        }
        DatasetChangeError::Refused(Refused::Removing) => {
            DatasetApiError::aborted("this name belongs to a removal until it finishes".to_owned())
                .with_reason("OPERATION_UNDER_WAY")
                .create()
        }
        DatasetChangeError::Table(source) => {
            tracing::error!(error = ?source, "a dataset's table could not be reached");
            CanonicalError::internal("the dataset's records could not be reached").create()
        }
        DatasetChangeError::Store(source) => DatasetApiError::dataset_store_error(source),
        DatasetChangeError::Definitions(source) => DatasetApiError::definition_store_error(source),
    }
}

fn invalid(violations: &[Violation]) -> CanonicalError {
    let Some((first, rest)) = violations.split_first() else {
        return DatasetApiError::invalid_field("body", "the declaration is not valid".to_owned());
    };

    let mut builder = DatasetApiError::invalid_argument().with_field_violation(
        &first.field,
        first.detail.clone(),
        first.reason_code(),
    );
    for violation in rest {
        builder = builder.with_field_violation(
            &violation.field,
            violation.detail.clone(),
            violation.reason_code(),
        );
    }

    builder.create()
}

fn would_break(broken: &[Broken]) -> CanonicalError {
    let Some((first, rest)) = broken.split_first() else {
        return DatasetApiError::failed_precondition()
            .with_precondition_violation("name", "a metric reads this dataset", "would_break")
            .with_override(Http::status_code(StatusCode::CONFLICT.as_u16()))
            .create();
    };

    let mut builder = DatasetApiError::failed_precondition().with_precondition_violation(
        &first.metric,
        first.why.clone(),
        "would_break",
    );
    for one in rest {
        builder = builder.with_precondition_violation(&one.metric, one.why.clone(), "would_break");
    }
    let builder = builder.with_override(Http::status_code(StatusCode::CONFLICT.as_u16()));

    builder.create()
}

#[cfg(test)]
mod tests;
