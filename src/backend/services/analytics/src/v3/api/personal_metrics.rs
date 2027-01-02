use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Extension, Path};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use chrono::{SecondsFormat, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use toolkit::api::{OpenApiRegistry, OperationBuilder, ParamSpec};
use toolkit_canonical_errors::{CanonicalError, resource_error};
use utoipa::ToSchema;

use super::AppState;
use super::dashboard_widgets::{
    MAX_CONCURRENT_WIDGET_RUNS, WIDGET_RUN_ACQUIRE_TIMEOUT_SECS, run_slot,
};
use super::definitions::owner_names;
use super::errors::ApiErrors;
use super::metric_drilldown::REBUILT;
use crate::v3::domain::access::{Caller, Owner, PersonId};
use crate::v3::domain::definition::{DefinitionId, DefinitionKind};
use crate::v3::domain::drilldown::{DEFAULT_PAGE_ROWS, DrilldownError, Records};
use crate::v3::domain::personal::values::Listed;
use crate::v3::domain::query::metric_query::MetricQueryError;
use crate::v3::domain::query::time_window::{RequestedRange, Window, canonical_date};
use crate::v3::domain::surfaces::CustomError;
use crate::v3::store::identity::IdentityError;

const PERSONS_NOT_VISIBLE: &str = "the caller cannot see every person asked for";
const RUNS_BUSY: &str = "every metric run slot is taken; try again shortly";
const NOT_READ: &str = "this personal metric could not be read";
const PERSON_REFUSED: &str = "the identity service refused a person id asked for";

#[resource_error("gts.cf.insight.insight_v3_core.personal_metrics.v1~")]
struct PersonalMetricApiError;

impl ApiErrors for PersonalMetricApiError {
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

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct RecordsRequest {
    person_id: String,
    from: String,
    /// The day after the last day of the period: the period ends before it.
    to: String,
    #[serde(default)]
    cursor: Option<String>,
}

impl toolkit::api::api_dto::RequestApiDto for RecordsRequest {}

pub(crate) fn register_routes(
    router: Router,
    openapi: &dyn OpenApiRegistry,
    state: &Arc<AppState>,
) -> Router {
    let list = OperationBuilder::get("/v1/personal-metrics")
        .operation_id("insight_v3_core.personal_metrics.list")
        .summary("List the personal metrics the caller sees, with who shared each and when")
        .authenticated()
        .no_license_required()
        .exposed()
        .json_response(
            StatusCode::OK,
            "Each metric's id, label, unit, format, direction, description, calculation and sharer",
        )
        .error_401(openapi)
        .error_403(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(list_metrics)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()));

    let values = OperationBuilder::post("/v1/personal-metrics/values")
        .operation_id("insight_v3_core.personal_metrics.values")
        .summary(
            "Read personal metrics the caller sees for each person and team asked for, over a period",
        )
        .authenticated()
        .no_license_required()
        .exposed()
        .json_request::<values::ValuesRequest>(openapi, "The metrics, persons, teams and period")
        .json_response(
            StatusCode::OK,
            "One value per metric and person, and per metric and team; null where no rows count. \
             A metric that could not be read gives no values and is listed in `errors`, \
             with a `detail` for an administrator",
        )
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_429(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(values::read_values)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()));

    let records = OperationBuilder::post("/v1/personal-metrics/{id}/records")
        .operation_id("insight_v3_core.personal_metrics.records")
        .summary(
            "Read the rows behind one person's value of a personal metric the caller sees, newest first, one page at a time",
        )
        .authenticated()
        .no_license_required()
        .exposed()
        .param(ParamSpec::path("id").description("Metric id"))
        .json_request::<RecordsRequest>(openapi, "The person, the period and the cursor to the next page")
        .json_response(
            StatusCode::OK,
            "One page of the person's rows, its columns, the cursor to the next, \
             and in `value` the key of the column that holds each row's value, \
             when a column holds it",
        )
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_429(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(read_records)
        .register(Router::new(), openapi)
        .layer(Extension(state.clone()));

    router.merge(list).merge(values).merge(records)
}

async fn list_metrics(
    Extension(state): Extension<Arc<AppState>>,
    auth: crate::v3::api::Authenticated,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::caller(&state, &auth, unidentified).await?;

    let listed = state
        .of(caller.tenant)
        .personal_metrics(caller)
        .listed()
        .await
        .map_err(PersonalMetricApiError::custom_error)?;
    let sharers = listed
        .iter()
        .filter_map(|listed| listed.shown.shared_by.as_ref())
        .map(|grant| Owner::Person(grant.granted_by));
    let bearer = auth.bearer()?;
    let names = owner_names(&state, &bearer, sharers).await;

    let metrics: Vec<Value> = listed
        .iter()
        .map(|listed| listed_json(listed, &names))
        .collect();
    Ok(Json(json!({ "metrics": metrics })).into_response())
}

async fn read_records(
    Extension(state): Extension<Arc<AppState>>,
    Path(id): Path<String>,
    auth: crate::v3::api::Authenticated,
    body: Result<Json<RecordsRequest>, JsonRejection>,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::caller(&state, &auth, unidentified).await?;
    let Json(request) = body.map_err(|error| PersonalMetricApiError::unreadable_body(&error))?;
    let person = PersonId::parse(&request.person_id).ok_or_else(|| {
        invalid(
            "person_id",
            format!("`{}` is not a person id", request.person_id),
        )
    })?;
    let window = window(&request.from, &request.to)?;
    let missing = || PersonalMetricApiError::malformed_id(DefinitionKind::Metric, &id);
    let metric = DefinitionId::parse(&id).map_err(|_| missing())?;

    let personal_metric = state
        .of(caller.tenant)
        .personal_metrics(caller)
        .asked(std::slice::from_ref(&metric))
        .await
        .map_err(PersonalMetricApiError::custom_error)?
        .pop()
        .ok_or_else(missing)?;
    require_visible(&state, &auth, &[person], "person_id").await?;

    // INVARIANT: the permit lives until the records answer; it is what caps
    // concurrent metric runs at MAX_CONCURRENT_WIDGET_RUNS.
    let _permit = run_slot(&state).await.ok_or_else(runs_busy)?;
    let asked = Records {
        person,
        window,
        search: None,
        cursor: request.cursor,
        limit: DEFAULT_PAGE_ROWS,
    };
    let page = state
        .of(caller.tenant)
        .drilldowns()
        .records(&personal_metric, &asked)
        .await
        .map_err(|error| records_error(caller, &personal_metric.id, error))?;

    Ok(Json(records::records_out(page, &personal_metric.settings)).into_response())
}

fn window(from: &str, to: &str) -> Result<Window, CanonicalError> {
    let not_a_day = |field: &str, value: &str| {
        invalid(field, format!("`{value}` is not a day written YYYY-MM-DD"))
    };
    let first = canonical_date(from).ok_or_else(|| not_a_day("from", from))?;
    let after = canonical_date(to).ok_or_else(|| not_a_day("to", to))?;
    if after <= first {
        return Err(invalid(
            "to",
            "`to` is the day after the period, so it comes after `from`".to_owned(),
        ));
    }

    RequestedRange::Interval {
        from: first,
        to: after,
    }
    .resolve(Utc::now())
    .map(Window::unbucketed)
    .map_err(|error| invalid("to", error.to_string()))
}

async fn require_visible(
    state: &AppState,
    auth: &crate::v3::api::Authenticated,
    persons: &[PersonId],
    field: &str,
) -> Result<(), CanonicalError> {
    let bearer = auth.bearer()?;

    let visible = state
        .identity()
        .visible(&bearer, persons)
        .await
        .map_err(|error| {
            if matches!(error, IdentityError::Refused(400)) {
                tracing::warn!(%error, "identity refused a person id asked for");
                return invalid(field, PERSON_REFUSED.to_owned());
            }
            if error.is_about_the_caller() {
                tracing::warn!(%error, "identity refused to say which persons the caller sees");
                return unidentified();
            }
            tracing::error!(%error, "the persons the caller sees could not be read");
            CanonicalError::internal("the persons the caller sees could not be read").create()
        })?;

    let unseen = persons
        .iter()
        .filter(|person| !visible.contains(person))
        .count();
    if unseen == 0 {
        return Ok(());
    }

    tracing::warn!(
        unseen,
        "personal values refused: the caller cannot see a person asked for"
    );
    Err(PersonalMetricApiError::permission_denied()
        .with_reason(PERSONS_NOT_VISIBLE)
        .create())
}

fn read_error(caller: Caller, metric: &str, field: &str, error: CustomError) -> CanonicalError {
    match error {
        CustomError::Compile(source @ MetricQueryError::RangeExceedsMaximum(_)) => {
            invalid(field, format!("metric `{metric}`: {source}"))
        }
        error @ (CustomError::Body(_) | CustomError::Compile(_)) => {
            tracing::error!(%error, metric_id = metric, "a stored personal metric cannot be read");
            if caller.is_administrator() {
                return stored_fault(metric, &error);
            }
            not_read()
        }
        error if caller.is_administrator() => PersonalMetricApiError::custom_error(error),
        error => {
            tracing::error!(%error, metric_id = metric, "a personal metric read for a member failed");
            not_read()
        }
    }
}

fn records_error(caller: Caller, metric: &str, error: DrilldownError) -> CanonicalError {
    let said = error.to_string();

    match error {
        DrilldownError::Custom(source) => read_error(caller, metric, "to", source),
        DrilldownError::Cursor(_) => invalid("cursor", said),
        DrilldownError::Rebuilt => PersonalMetricApiError::failed_precondition()
            .with_precondition_violation("metric source", REBUILT, "SOURCE_REBUILT")
            .create(),
        DrilldownError::Sort(_)
        | DrilldownError::PageSize
        | DrilldownError::Reserved(_)
        | DrilldownError::Point(_)
        | DrilldownError::DetailsDiffer(_) => {
            tracing::error!(
                said,
                metric_id = metric,
                "the records of a personal metric cannot be paged"
            );
            not_read()
        }
    }
}

fn stored_fault(metric: &str, error: &CustomError) -> CanonicalError {
    PersonalMetricApiError::data_loss(format!("metric `{metric}`: {error}"))
        .with_resource(metric)
        .create()
}

fn not_read() -> CanonicalError {
    CanonicalError::internal(NOT_READ).create()
}

fn listed_json(listed: &Listed, names: &HashMap<PersonId, String>) -> Value {
    let personal_metric = &listed.shown.personal_metric;
    let shared_by = listed.shown.shared_by.as_ref().map(|grant| {
        json!({
            "person_id": grant.granted_by.to_string(),
            "name": names.get(&grant.granted_by),
            "at": grant.created_at.to_rfc3339_opts(SecondsFormat::Millis, true),
        })
    });

    let mut shown = json!({
        "id": personal_metric.id,
        "label": personal_metric.name,
        "unit": personal_metric.settings.unit,
        "format": personal_metric.settings.format,
        "direction": personal_metric.settings.direction,
        "description": personal_metric.settings.description,
        "calculation": listed.calculation,
        "shared_by": shared_by,
    });
    if let Some(level) = listed.level {
        shown["p"] = json!(level);
    }

    shown
}

fn invalid(field: &str, detail: String) -> CanonicalError {
    PersonalMetricApiError::invalid_field(field, detail)
}

fn runs_busy() -> CanonicalError {
    tracing::warn!(
        capacity = MAX_CONCURRENT_WIDGET_RUNS,
        "personal metric run capacity exhausted"
    );
    PersonalMetricApiError::resource_exhausted(RUNS_BUSY)
        .with_quota_violation("metric runs", "concurrency limit reached")
        .with_quota_violation_retry_after_seconds(WIDGET_RUN_ACQUIRE_TIMEOUT_SECS)
        .create()
}

fn unidentified() -> CanonicalError {
    PersonalMetricApiError::permission_denied()
        .with_reason(crate::v3::api::UNIDENTIFIED)
        .create()
}

mod records;
mod values;

#[cfg(test)]
mod tests;
