use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Extension, Path};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use toolkit::api::{OpenApiRegistry, OperationBuilder, ParamSpec};
use toolkit_canonical_errors::{CanonicalError, resource_error};
use utoipa::ToSchema;

use super::AppState;
use super::errors::ApiErrors;
use crate::v3::domain::access::Caller;
use crate::v3::domain::definition::{DefinitionId, DefinitionKind};
use crate::v3::domain::drilldown::{
    Asked, Column, CursorError, DEFAULT_PAGE_ROWS, DrilldownError, MAX_PAGE_ROWS, Page, Point,
    PointError, Row, Sort,
};
use crate::v3::domain::kinds::widget::Role;
use crate::v3::domain::metric_run::Drilled;
use crate::v3::domain::query::metric_query::{ColumnKind, MetricQueryError, Unit};
use crate::v3::domain::query::time_window::{Grain, WindowRequest};
use crate::v3::domain::surfaces::CustomError;

pub(crate) const MAX_CONCURRENT_PAGES: usize = 8;
const ACQUIRE_TIMEOUT_SECS: u64 = 2;
pub(super) const REBUILT: &str =
    "The table behind this metric was made again while it was being read; start again.";
const NOT_READ: &str = "the rows behind this widget could not be read";

#[resource_error("gts.cf.insight.insight_v3_core.metric_drilldown.v1~")]
struct DrilldownApiError;

impl ApiErrors for DrilldownApiError {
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

pub(crate) fn register_routes(
    router: Router,
    openapi: &dyn OpenApiRegistry,
    state: Arc<AppState>,
) -> Router {
    let page = OperationBuilder::post("/v1/metrics/{id}/drilldown")
        .operation_id("insight_v3_core.metrics.drilldown")
        .summary("Read a metric's rows one ordered page at a time")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(ParamSpec::path("id").description("Metric id"))
        .json_request::<DrilldownBody>(openapi, "How the page is ordered, cut and continued")
        .json_response(
            StatusCode::OK,
            "One page of rows, and the cursor to the next",
        )
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_429(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(page_metric)
        .register(Router::new(), openapi)
        .layer(Extension(state));

    router.merge(page)
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Direction {
    Asc,
    Desc,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
struct SortBody {
    key: String,
    direction: Direction,
}

/// What a caller may ask a page for. An absent body asks for the first page
/// of the whole result, in the metric's own order.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct DrilldownBody {
    #[serde(default)]
    range: Option<String>,
    #[serde(default)]
    bucket: Option<bool>,
    #[serde(default)]
    sort: Option<SortBody>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    cursor: Option<String>,
    /// The values of a clicked chart mark, by role. Only the widget drilldown
    /// route takes a point; the metric route refuses each role.
    #[serde(default)]
    point: Option<BTreeMap<Role, serde_json::Value>>,
}

impl toolkit::api::api_dto::RequestApiDto for DrilldownBody {}

/// The read as the service performed it. `sort` is always the effective
/// order, never the caller's omission.
#[derive(Debug, Serialize, ToSchema)]
struct Selection {
    metric: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    range: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bucket: Option<bool>,
    sort: SortBody,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    point: BTreeMap<Role, serde_json::Value>,
}

#[derive(Debug, Serialize, ToSchema)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The API exposes independent display flags for each column."
)]
pub(super) struct ColumnOut {
    key: String,
    pub(super) label: String,
    r#type: &'static str,
    sortable: bool,
    percent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    unit: Option<&'static str>,
    exact: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    currency: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    day: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RowOut {
    values: serde_json::Map<String, serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    link: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
struct DrilldownResponse {
    selection: Selection,
    columns: Vec<ColumnOut>,
    rows: Vec<RowOut>,
    next_cursor: Option<String>,
}

async fn page_metric(
    Extension(state): Extension<Arc<AppState>>,
    Path(id): Path<String>,
    auth: crate::v3::api::Authenticated,
    body: Result<Option<Json<serde_json::Value>>, JsonRejection>,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::require_admin(&state, &auth, || {
        DrilldownApiError::permission_denied()
            .with_reason(crate::v3::api::ADMIN_ONLY)
            .create()
    })
    .await?;

    let name = DefinitionId::parse(&id)
        .map_err(|_| DrilldownApiError::malformed_id(DefinitionKind::Metric, &id))?;

    let grain = state
        .of(caller.tenant)
        .metric_runs()
        .grain_of(&name)
        .await
        .map_err(|error| drilldown_error(caller, DrilldownError::Custom(error), &name))?;

    read_page(&state, caller, &Drilled::one(name), body, &[], grain).await
}

pub(super) async fn read_page(
    state: &AppState,
    caller: Caller,
    drilled: &Drilled,
    body: Result<Option<Json<serde_json::Value>>, JsonRejection>,
    roles: &[(Role, String)],
    grain: Option<Grain>,
) -> Result<Response, CanonicalError> {
    let asked = asked(body, roles, grain)?;

    // INVARIANT: held across the read. The permit is this request's share of
    // MAX_CONCURRENT_PAGES, and the read is what it bounds.
    let _permit = acquire(state).await?;
    let page = state
        .of(caller.tenant)
        .drilldowns()
        .page(drilled, &asked)
        .await
        .map_err(|error| drilldown_error(caller, error, drilled.first()))?;

    Ok(Json(response(drilled.first().as_str(), &asked, page)).into_response())
}

fn asked(
    body: Result<Option<Json<serde_json::Value>>, JsonRejection>,
    roles: &[(Role, String)],
    grain: Option<Grain>,
) -> Result<Asked, CanonicalError> {
    let body = body.map_err(|error| DrilldownApiError::unreadable_body(&error))?;
    let written = match body {
        Some(Json(value)) => serde_json::from_value::<DrilldownBody>(value)
            .map_err(|error| DrilldownApiError::invalid_field("body", error.to_string()))?,
        None => DrilldownBody::default(),
    };
    let window = WindowRequest::parse(written.range.as_deref(), written.bucket)
        .map_err(|error| DrilldownApiError::window_error(&error))?;
    let point = Point::resolve(written.point.unwrap_or_default(), roles)
        .map_err(|error| point_error(&error))?;

    Ok(Asked {
        window,
        grain,
        range: written.range,
        bucket: written.bucket,
        sort: written.sort.map(|sort| Sort {
            key: sort.key,
            descending: matches!(sort.direction, Direction::Desc),
        }),
        limit: written.limit.unwrap_or(DEFAULT_PAGE_ROWS),
        cursor: written.cursor,
        point,
    })
}

async fn acquire(state: &AppState) -> Result<tokio::sync::OwnedSemaphorePermit, CanonicalError> {
    let slots = state.drilldown_slots();
    tokio::time::timeout(
        Duration::from_secs(ACQUIRE_TIMEOUT_SECS),
        Arc::clone(slots).acquire_owned(),
    )
    .await
    .map_err(|_| {
        tracing::warn!(
            capacity = MAX_CONCURRENT_PAGES,
            available = slots.available_permits(),
            "metric drilldown capacity exhausted"
        );
        busy()
    })?
    .map_err(|_| busy())
}

fn busy() -> CanonicalError {
    DrilldownApiError::resource_exhausted("every drilldown slot is taken; try again shortly")
        .with_quota_violation("metric drilldown pages", "concurrency limit reached")
        .with_quota_violation_retry_after_seconds(ACQUIRE_TIMEOUT_SECS)
        .create()
}

fn response(metric: &str, asked: &Asked, page: Page) -> DrilldownResponse {
    DrilldownResponse {
        selection: Selection {
            metric: metric.to_owned(),
            range: asked.range.clone(),
            bucket: asked.bucket,
            sort: SortBody {
                key: page.sort.key,
                direction: if page.sort.descending {
                    Direction::Desc
                } else {
                    Direction::Asc
                },
            },
            point: page.point,
        },
        columns: page
            .columns
            .iter()
            .map(|column| column_out(column, true))
            .collect(),
        rows: rows_out(page.rows),
        next_cursor: page.next_cursor,
    }
}

pub(super) fn rows_out(rows: Vec<Row>) -> Vec<RowOut> {
    rows.into_iter()
        .map(|row| RowOut {
            values: row.values,
            link: row.link,
        })
        .collect()
}

pub(super) fn column_out(column: &Column, sortable: bool) -> ColumnOut {
    ColumnOut {
        key: column.key.clone(),
        label: column
            .label
            .clone()
            .map_or_else(|| column.key.clone(), String::from),
        r#type: match column.kind {
            ColumnKind::Text => "string",
            ColumnKind::Number => "number",
            ColumnKind::Date => "date",
        },
        sortable,
        percent: column.percent,
        unit: column.unit.map(Unit::as_str),
        exact: column.exact,
        currency: column
            .currency
            .as_ref()
            .map(|currency| currency.as_str().to_owned()),
        day: column.day,
    }
}

fn point_error(error: &PointError) -> CanonicalError {
    DrilldownApiError::invalid_field(&format!("point.{}", error.role()), error.to_string())
}

fn not_read() -> CanonicalError {
    CanonicalError::internal(NOT_READ).create()
}

// SAFETY: a member gets the cause only of a refusal of what the request asked. Any other failure can name a library id or a warehouse table.
fn hidden_from_member(error: &DrilldownError) -> bool {
    match error {
        DrilldownError::Custom(CustomError::Compile(MetricQueryError::RangeExceedsMaximum(_)))
        | DrilldownError::Sort(_)
        | DrilldownError::PageSize
        | DrilldownError::Cursor(_)
        | DrilldownError::Rebuilt
        | DrilldownError::Point(_) => false,
        DrilldownError::Custom(_)
        | DrilldownError::Reserved(_)
        | DrilldownError::DetailsDiffer(_) => true,
    }
}

fn drilldown_error(caller: Caller, error: DrilldownError, name: &DefinitionId) -> CanonicalError {
    let said = error.to_string();
    if !caller.is_administrator() && hidden_from_member(&error) {
        tracing::error!(
            said,
            metric_id = name.as_str(),
            "a drilldown read for a member failed"
        );
        return not_read();
    }

    match error {
        DrilldownError::Custom(source) => DrilldownApiError::custom_error(source),
        DrilldownError::Sort(column) => DrilldownApiError::invalid_field(
            "sort.key",
            format!("`{column}` is not a column of `{}`", name.as_str()),
        ),
        DrilldownError::PageSize => DrilldownApiError::invalid_field(
            "limit",
            format!("a page holds between 1 and {MAX_PAGE_ROWS} rows"),
        ),
        DrilldownError::Cursor(
            CursorError::Malformed | CursorError::Version | CursorError::Selection,
        ) => DrilldownApiError::invalid_field("cursor", said),
        DrilldownError::Rebuilt => DrilldownApiError::failed_precondition()
            .with_precondition_violation("metric source", REBUILT, "SOURCE_REBUILT")
            .create(),
        DrilldownError::Reserved(_) => DrilldownApiError::invalid_field("body", said),
        DrilldownError::Point(error) => point_error(&error),
        DrilldownError::DetailsDiffer(_) => DrilldownApiError::failed_precondition()
            .with_precondition_violation("detail metrics", said, "DETAILS_DIFFER")
            .create(),
    }
}

#[cfg(test)]
pub(super) mod tests;
