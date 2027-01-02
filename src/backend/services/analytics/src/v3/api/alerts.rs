use std::sync::Arc;
use std::time::Duration;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Extension, Path, Query};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use insight_audit::{Action, Target};
use serde::{Deserialize, Serialize};
use toolkit::api::{OpenApiRegistry, OperationBuilder, ParamSpec};
use toolkit_canonical_errors::{CanonicalError, Http, resource_error};
use utoipa::ToSchema;

use super::AppState;
use super::audit::{ALERT, Audit};
use super::errors::ApiErrors;
use crate::v3::domain::alerts::condition::{ConditionShape, Witness};
use crate::v3::domain::alerts::rule::{AlertRule, AlertSummary, Notification};
use crate::v3::domain::alerts::rules::{AlertsError, PreviewDraft};
use crate::v3::domain::alerts::{Outcome, RuleDraft, RuleError, UnknownReason};
use crate::v3::domain::definition::{MAX_PAGE_LIMIT, Page};

pub(crate) const MAX_CONCURRENT_PREVIEWS: usize = 4;
const PREVIEW_ACQUIRE_TIMEOUT_SECS: u64 = 2;
pub(crate) const PREVIEWS_BUSY: &str = "every preview slot is taken; try again shortly";

#[resource_error("gts.cf.insight.insight_v3_core.alerts.v1~")]
struct AlertApiError;

impl ApiErrors for AlertApiError {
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

#[derive(Debug, Default, Deserialize)]
struct Search {
    #[serde(default)]
    q: String,
    limit: Option<u64>,
    offset: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
struct Paged {
    limit: Option<u64>,
    offset: Option<u64>,
}

/// Turning a rule on or off names the revision it expects to change.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct EnabledRequest {
    expected_revision: u32,
}

impl toolkit::api::api_dto::RequestApiDto for EnabledRequest {}

impl toolkit::api::api_dto::ResponseApiDto for RuleResponse {}
impl toolkit::api::api_dto::ResponseApiDto for AlertsPage {}
impl toolkit::api::api_dto::ResponseApiDto for NotificationsPage {}
impl toolkit::api::api_dto::ResponseApiDto for DestinationsResponse {}
impl toolkit::api::api_dto::ResponseApiDto for PreviewResponse {}

/// One page of alerts, by name, and how many match in all.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct AlertsPage {
    alerts: Vec<SummaryResponse>,
    total: u64,
    limit: u64,
    offset: u64,
}

/// One alert as a listing shows it.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct SummaryResponse {
    id: String,
    name: String,
    metric: String,
    enabled: bool,
}

/// One page of a rule's notifications, newest first.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct NotificationsPage {
    notifications: Vec<NotificationResponse>,
    limit: u64,
    offset: u64,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct DestinationsResponse {
    destinations: Vec<DestinationResponse>,
}

/// A rule as a reader is shown it.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct RuleResponse {
    /// The handle every other operation takes.
    id: String,
    name: String,
    metric: String,
    /// As a draft writes it. A number past ±(2^53 − 1) is a digit string,
    /// which a JavaScript reader would otherwise round; a draft takes it
    /// back as it is.
    #[schema(value_type = ConditionShape)]
    condition: serde_json::Value,
    /// Result columns the witness keeps beside the condition's.
    context_columns: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    range: Option<String>,
    interval_secs: u32,
    destination: String,
    enabled: bool,
    revision: u32,
    state: StateResponse,
    created_at: String,
    updated_at: String,
}

/// What the latest checks left: when, what was found, and whether the
/// last valid check saw the condition met.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct StateResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    last_evaluated_at: Option<String>,
    /// `breach`, `no_breach` or `unknown`; absent before the first check.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_outcome: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_reason: Option<&'static str>,
    /// The rows the last valid check judged; absent while it was unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_witness: Option<WitnessResponse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_valid_breached: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    breached_since: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct NotificationResponse {
    id: String,
    rule_revision: u32,
    /// The id of the metric checked.
    metric: String,
    /// What the metric was called when the notification was owed; null
    /// where only its id is known.
    metric_name: Option<String>,
    /// The condition the notification was owed under.
    #[schema(value_type = ConditionShape)]
    condition: serde_json::Value,
    /// The columns the rule asked the witness to keep beside the condition's.
    context_columns: Vec<String>,
    /// The rows the check saw that owed it.
    witness: WitnessResponse,
    evaluated_at: String,
    destination: String,
    /// `pending`, `cancelled`, `sent` or `failed`.
    status: &'static str,
    attempts: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_receipt: Option<String>,
    created_at: String,
}

/// The rows a check judged: how many passed of how many, and up to five of
/// them, holding the metric's group-by columns, then the columns the
/// condition reads, then the rule's context columns.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct WitnessResponse {
    matched: u64,
    answered: u64,
    columns: Vec<String>,
    /// One list of cells per row, in `columns` order, as the run answered
    /// them; text is cut to 256 characters.
    rows: Vec<Vec<serde_json::Value>>,
}

/// What a check of the draft would find now. Nothing is recorded.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct PreviewResponse {
    /// `breach`, `no_breach` or `unknown`.
    outcome: &'static str,
    /// Why the check could not tell; null unless the outcome is `unknown`.
    reason: Option<&'static str>,
    /// The rows judged; null when the outcome is `unknown`.
    witness: Option<WitnessResponse>,
}

pub(crate) fn witness_response(witness: &Witness) -> WitnessResponse {
    WitnessResponse {
        matched: witness.matched,
        answered: witness.answered,
        columns: witness.columns.clone(),
        rows: witness.rows.as_slice().to_vec(),
    }
}

pub(crate) fn preview_response(outcome: &Outcome) -> PreviewResponse {
    PreviewResponse {
        outcome: outcome.as_str(),
        reason: outcome.reason().map(UnknownReason::as_str),
        witness: outcome.witness().map(witness_response),
    }
}

#[derive(Debug, Serialize, ToSchema)]
struct DestinationResponse {
    name: String,
    provider: String,
}

pub(crate) fn rule_response(rule: &AlertRule) -> RuleResponse {
    RuleResponse {
        id: shown(rule.id),
        name: rule.spec.name.as_str().to_owned(),
        metric: rule.spec.metric.as_str().to_owned(),
        condition: rule.spec.condition.to_json(),
        context_columns: rule.spec.context_columns.clone(),
        range: rule.spec.range.clone(),
        interval_secs: rule.spec.interval_secs,
        destination: rule.spec.destination.clone(),
        enabled: rule.enabled,
        revision: rule.revision,
        state: StateResponse {
            last_evaluated_at: rule.state.last_evaluated_at.map(|at| at.to_rfc3339()),
            last_outcome: rule.state.last_outcome.as_ref().map(Outcome::as_str),
            last_reason: rule.state.last_reason().map(UnknownReason::as_str),
            last_witness: rule
                .state
                .last_outcome
                .as_ref()
                .and_then(Outcome::witness)
                .map(witness_response),
            last_valid_breached: rule.state.last_valid_breached,
            breached_since: rule.state.breached_since.map(|at| at.to_rfc3339()),
        },
        created_at: rule.created_at.to_rfc3339(),
        updated_at: rule.updated_at.to_rfc3339(),
    }
}

pub(crate) fn summary_response(summary: &AlertSummary) -> SummaryResponse {
    SummaryResponse {
        id: shown(summary.id),
        name: summary.name.as_str().to_owned(),
        metric: summary.metric.as_str().to_owned(),
        enabled: summary.enabled,
    }
}

pub(crate) fn shown(id: uuid::Uuid) -> String {
    id.simple().to_string()
}

pub(crate) fn notification_response(notification: &Notification) -> NotificationResponse {
    NotificationResponse {
        id: shown(notification.id),
        rule_revision: notification.rule_revision,
        metric: notification.metric.as_str().to_owned(),
        metric_name: notification.metric_name.clone(),
        condition: notification.condition.to_json(),
        context_columns: notification.context_columns.clone(),
        witness: witness_response(&notification.witness),
        evaluated_at: notification.evaluated_at.to_rfc3339(),
        destination: notification.destination.clone(),
        status: notification.status.as_str(),
        attempts: notification.attempts,
        last_error: notification.last_error.clone(),
        provider_receipt: notification.provider_receipt.clone(),
        created_at: notification.created_at.to_rfc3339(),
    }
}

fn id_param() -> ParamSpec {
    ParamSpec::path("id").description("Alert id, as create answered it")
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
    let registered = [
        list_route(openapi),
        create_route(openapi),
        put_route(openapi),
        get_route(openapi),
        delete_route(openapi),
        enable_route(openapi),
        disable_route(openapi),
        notifications_route(openapi),
        destinations_route(openapi),
        preview_route(openapi),
    ];

    registered.into_iter().fold(router, |router, route| {
        router.merge(route.layer(Extension(Arc::clone(state))))
    })
}

fn page_params(skipped: &str) -> [ParamSpec; 2] {
    [
        query_param(
            "limit",
            "integer",
            &format!("Page size, 1 to {MAX_PAGE_LIMIT}"),
        ),
        query_param("offset", "integer", skipped),
    ]
}

fn list_route(openapi: &dyn OpenApiRegistry) -> Router {
    let [limit, offset] = page_params("Alerts to skip");

    OperationBuilder::get("/v1/alerts")
        .operation_id("insight_v3_core.alerts.list")
        .summary("List alerts, or the ones matching ?q=")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(query_param(
            "q",
            "string",
            "Text to look for in a name or in the metric it watches",
        ))
        .param(limit)
        .param(offset)
        .json_response_with_schema::<AlertsPage>(
            openapi,
            StatusCode::OK,
            "One page of alerts, and how many match",
        )
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(list_alerts)
        .register(Router::new(), openapi)
}

fn create_route(openapi: &dyn OpenApiRegistry) -> Router {
    OperationBuilder::post("/v1/alerts")
        .operation_id("insight_v3_core.alerts.create")
        .summary("Create an alert")
        .authenticated()
        .no_license_required()
        .exposed()
        .json_request::<RuleDraft>(openapi, "The rule")
        .json_response_with_schema::<RuleResponse>(
            openapi,
            StatusCode::CREATED,
            "The rule as stored, with its id",
        )
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_409(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(create_alert)
        .register(Router::new(), openapi)
}

fn put_route(openapi: &dyn OpenApiRegistry) -> Router {
    OperationBuilder::put("/v1/alerts/{id}")
        .operation_id("insight_v3_core.alerts.replace")
        .summary("Replace an alert at its expected revision")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(id_param())
        .json_request::<RuleDraft>(openapi, "The rule")
        .json_response_with_schema::<RuleResponse>(openapi, StatusCode::OK, "The rule as stored")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_409(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(put_alert)
        .register(Router::new(), openapi)
}

fn get_route(openapi: &dyn OpenApiRegistry) -> Router {
    OperationBuilder::get("/v1/alerts/{id}")
        .operation_id("insight_v3_core.alerts.get")
        .summary("Read an alert and what its latest check found")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(id_param())
        .json_response_with_schema::<RuleResponse>(
            openapi,
            StatusCode::OK,
            "The rule and its state",
        )
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(get_alert)
        .register(Router::new(), openapi)
}

fn delete_route(openapi: &dyn OpenApiRegistry) -> Router {
    OperationBuilder::delete("/v1/alerts/{id}")
        .operation_id("insight_v3_core.alerts.delete")
        .summary("Remove an alert, its schedule and its notifications")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(id_param())
        .no_content_response(StatusCode::NO_CONTENT, "Alert removed")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(delete_alert)
        .register(Router::new(), openapi)
}

fn enable_route(openapi: &dyn OpenApiRegistry) -> Router {
    OperationBuilder::post("/v1/alerts/{id}/enable")
        .operation_id("insight_v3_core.alerts.enable")
        .summary("Turn an alert's checks on")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(id_param())
        .json_request::<EnabledRequest>(openapi, "The revision this expects to change")
        .json_response_with_schema::<RuleResponse>(openapi, StatusCode::OK, "The rule as stored")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_409(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(enable_alert)
        .register(Router::new(), openapi)
}

fn disable_route(openapi: &dyn OpenApiRegistry) -> Router {
    OperationBuilder::post("/v1/alerts/{id}/disable")
        .operation_id("insight_v3_core.alerts.disable")
        .summary("Turn an alert's checks off and withdraw what it has not sent")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(id_param())
        .json_request::<EnabledRequest>(openapi, "The revision this expects to change")
        .json_response_with_schema::<RuleResponse>(openapi, StatusCode::OK, "The rule as stored")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_409(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(disable_alert)
        .register(Router::new(), openapi)
}

fn notifications_route(openapi: &dyn OpenApiRegistry) -> Router {
    let [limit, offset] = page_params("Notifications to skip");

    OperationBuilder::get("/v1/alerts/{id}/notifications")
        .operation_id("insight_v3_core.alerts.notifications")
        .summary("The notifications an alert's checks have owed, newest first")
        .authenticated()
        .no_license_required()
        .exposed()
        .param(id_param())
        .param(limit)
        .param(offset)
        .json_response_with_schema::<NotificationsPage>(
            openapi,
            StatusCode::OK,
            "One page of notifications",
        )
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(list_notifications)
        .register(Router::new(), openapi)
}

fn destinations_route(openapi: &dyn OpenApiRegistry) -> Router {
    OperationBuilder::get("/v1/alert-destinations")
        .operation_id("insight_v3_core.alerts.destinations")
        .summary("The destinations an alert may send to")
        .authenticated()
        .no_license_required()
        .exposed()
        .json_response_with_schema::<DestinationsResponse>(
            openapi,
            StatusCode::OK,
            "Every configured destination, by name",
        )
        .error_401(openapi)
        .error_403(openapi)
        .error_500(openapi)
        .handler(list_destinations)
        .register(Router::new(), openapi)
}

fn preview_route(openapi: &dyn OpenApiRegistry) -> Router {
    OperationBuilder::post("/v1/alerts/preview")
        .operation_id("insight_v3_core.alerts.preview")
        .summary("What a check of a metric, window and condition would find now")
        .authenticated()
        .no_license_required()
        .exposed()
        .json_request::<PreviewDraft>(openapi, "The metric, window and condition")
        .json_response_with_schema::<PreviewResponse>(
            openapi,
            StatusCode::OK,
            "The outcome and the rows judged; nothing is recorded",
        )
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_429(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(preview_alert)
        .register(Router::new(), openapi)
}

fn denied() -> CanonicalError {
    AlertApiError::permission_denied()
        .with_reason(crate::v3::api::ADMIN_ONLY)
        .create()
}

fn alerts<'a>(
    view: &'a crate::v3::api::TenantState<'_>,
) -> Result<crate::v3::domain::alerts::rules::AlertRules<'a>, CanonicalError> {
    view.alerts().ok_or_else(|| {
        AlertApiError::failed_precondition()
            .with_precondition_violation(
                "alerts",
                "alerts are not enabled on this installation",
                "disabled",
            )
            .create()
    })
}

pub(crate) fn alerts_error(error: AlertsError) -> CanonicalError {
    match error {
        AlertsError::Invalid(source) => rule_error(&source),
        AlertsError::MetricMissing(name) => {
            AlertApiError::invalid_field("metric", format!("metric `{name}` was not found"))
        }
        AlertsError::MetricUnreadable { .. } => {
            AlertApiError::invalid_field("metric", error.to_string())
        }
        AlertsError::NotFound(id) => {
            let id = shown(id);
            AlertApiError::missing(&id, format!("alert {id} was not found"))
        }
        AlertsError::RevisionRequired | AlertsError::RevisionOnCreate => {
            AlertApiError::invalid_field("expected_revision", error.to_string())
        }
        AlertsError::Conflict {
            id,
            current,
            expected,
        } => AlertApiError::failed_precondition()
            .with_precondition_violation(
                "expected_revision",
                format!(
                    "alert {} is at revision {current}, not {expected}",
                    shown(id)
                ),
                "revision",
            )
            .with_override(Http::status_code(StatusCode::CONFLICT.as_u16()))
            .create(),
        AlertsError::TooMany(limit) => AlertApiError::failed_precondition()
            .with_precondition_violation(
                "alerts",
                format!("this installation allows at most {limit} alerts"),
                "limit",
            )
            .with_override(Http::status_code(StatusCode::CONFLICT.as_u16()))
            .create(),
        AlertsError::Store(source) => {
            tracing::error!(error = ?source, "alert store operation failed");
            CanonicalError::internal("alert store operation failed").create()
        }
        AlertsError::Metric(source) => AlertApiError::custom_error(source),
    }
}

fn rule_error(error: &RuleError) -> CanonicalError {
    let field = match error {
        RuleError::Condition(source) => {
            return AlertApiError::invalid_field(&source.field(), source.problem.to_string());
        }
        RuleError::Name => "name",
        RuleError::Metric => "metric",
        RuleError::ContextColumns(_) => "context_columns",
        RuleError::Range(_) => "range",
        RuleError::Interval { .. } => "interval_secs",
        RuleError::Destination(_) => "destination",
    };

    AlertApiError::invalid_field(field, error.to_string())
}

fn page_error(error: crate::v3::domain::definition::PageError) -> CanonicalError {
    AlertApiError::invalid_field("limit", error.to_string())
}

fn parse_id(raw: &str) -> Result<uuid::Uuid, CanonicalError> {
    uuid::Uuid::parse_str(raw)
        .map_err(|_| AlertApiError::missing(raw, format!("alert {raw} was not found")))
}

pub(crate) fn audit_rule(audit: &Audit<'_>, action: Action, rule: &AlertRule) {
    audit.emit(
        action,
        Target::new(ALERT, rule.id.to_string()),
        serde_json::json!({ "name": rule.spec.name.as_str(), "revision": rule.revision }),
    );
}

async fn list_alerts(
    Extension(state): Extension<Arc<AppState>>,
    auth: crate::v3::api::Authenticated,
    Query(search): Query<Search>,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::require_admin(&state, &auth, denied).await?;
    let view = state.of(caller.tenant);
    let alerts = alerts(&view)?;

    let page = Page::parse(search.limit, search.offset).map_err(page_error)?;
    let found = alerts.page(&search.q, page).await.map_err(alerts_error)?;

    Ok(Json(AlertsPage {
        alerts: found.alerts.iter().map(summary_response).collect(),
        total: found.total,
        limit: page.limit(),
        offset: page.offset(),
    })
    .into_response())
}

async fn create_alert(
    Extension(state): Extension<Arc<AppState>>,
    auth: crate::v3::api::Authenticated,
    body: Result<Json<serde_json::Value>, JsonRejection>,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::require_admin(&state, &auth, denied).await?;
    let actor = caller.person;
    let view = state.of(caller.tenant);
    let alerts = alerts(&view)?;
    let Json(body) = body.map_err(|error| AlertApiError::unreadable_body(&error))?;

    let draft: RuleDraft = serde_json::from_value(body)
        .map_err(|error| AlertApiError::invalid_field("body", error.to_string()))?;

    let rule = alerts
        .create(&draft, Some(actor.uuid()))
        .await
        .map_err(alerts_error)?;
    audit_rule(
        &Audit::of_request(&state, &auth, caller),
        Action::AlertCreated,
        &rule,
    );

    Ok((StatusCode::CREATED, Json(rule_response(&rule))).into_response())
}

async fn put_alert(
    Extension(state): Extension<Arc<AppState>>,
    Path(id): Path<String>,
    auth: crate::v3::api::Authenticated,
    body: Result<Json<serde_json::Value>, JsonRejection>,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::require_admin(&state, &auth, denied).await?;
    let actor = caller.person;
    let view = state.of(caller.tenant);
    let alerts = alerts(&view)?;
    let Json(body) = body.map_err(|error| AlertApiError::unreadable_body(&error))?;

    let id = parse_id(&id)?;
    let draft: RuleDraft = serde_json::from_value(body)
        .map_err(|error| AlertApiError::invalid_field("body", error.to_string()))?;

    let rule = alerts
        .replace(id, &draft, Some(actor.uuid()))
        .await
        .map_err(alerts_error)?;
    audit_rule(
        &Audit::of_request(&state, &auth, caller),
        Action::AlertUpdated,
        &rule,
    );

    Ok(Json(rule_response(&rule)).into_response())
}

async fn preview_alert(
    Extension(state): Extension<Arc<AppState>>,
    auth: crate::v3::api::Authenticated,
    body: Result<Json<serde_json::Value>, JsonRejection>,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::require_admin(&state, &auth, denied).await?;
    let view = state.of(caller.tenant);
    let alerts = alerts(&view)?;
    let Json(body) = body.map_err(|error| AlertApiError::unreadable_body(&error))?;

    let draft: PreviewDraft = serde_json::from_value(body)
        .map_err(|error| AlertApiError::invalid_field("body", error.to_string()))?;

    // INVARIANT: the permit lives until the preview answers; it is what caps
    // concurrent previews at MAX_CONCURRENT_PREVIEWS.
    let _permit = preview_slot(&state).await?;
    let outcome = alerts.preview(&draft).await.map_err(alerts_error)?;

    Ok(Json(preview_response(&outcome)).into_response())
}

pub(crate) async fn preview_turn(state: &AppState) -> Option<tokio::sync::OwnedSemaphorePermit> {
    let slots = state.preview_slots();
    let waited = tokio::time::timeout(
        Duration::from_secs(PREVIEW_ACQUIRE_TIMEOUT_SECS),
        Arc::clone(slots).acquire_owned(),
    )
    .await;

    if let Ok(Ok(permit)) = waited {
        return Some(permit);
    }

    tracing::warn!(
        capacity = MAX_CONCURRENT_PREVIEWS,
        "alert preview capacity exhausted"
    );
    None
}

async fn preview_slot(
    state: &AppState,
) -> Result<tokio::sync::OwnedSemaphorePermit, CanonicalError> {
    preview_turn(state).await.ok_or_else(|| {
        AlertApiError::resource_exhausted(PREVIEWS_BUSY)
            .with_quota_violation("alert previews", "concurrency limit reached")
            .with_quota_violation_retry_after_seconds(PREVIEW_ACQUIRE_TIMEOUT_SECS)
            .create()
    })
}

async fn get_alert(
    Extension(state): Extension<Arc<AppState>>,
    Path(id): Path<String>,
    auth: crate::v3::api::Authenticated,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::require_admin(&state, &auth, denied).await?;
    let view = state.of(caller.tenant);
    let alerts = alerts(&view)?;

    let id = parse_id(&id)?;
    let rule = alerts.get(id).await.map_err(alerts_error)?;

    Ok(Json(rule_response(&rule)).into_response())
}

async fn delete_alert(
    Extension(state): Extension<Arc<AppState>>,
    Path(id): Path<String>,
    auth: crate::v3::api::Authenticated,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::require_admin(&state, &auth, denied).await?;
    let view = state.of(caller.tenant);
    let alerts = alerts(&view)?;

    let id = parse_id(&id)?;
    alerts.delete(id).await.map_err(alerts_error)?;
    Audit::of_request(&state, &auth, caller).emit(
        Action::AlertDeleted,
        Target::new(ALERT, id.to_string()),
        serde_json::json!({}),
    );

    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn enable_alert(
    Extension(state): Extension<Arc<AppState>>,
    Path(id): Path<String>,
    auth: crate::v3::api::Authenticated,
    body: Result<Json<EnabledRequest>, JsonRejection>,
) -> Result<Response, CanonicalError> {
    set_enabled(&state, &id, &auth, body, true).await
}

async fn disable_alert(
    Extension(state): Extension<Arc<AppState>>,
    Path(id): Path<String>,
    auth: crate::v3::api::Authenticated,
    body: Result<Json<EnabledRequest>, JsonRejection>,
) -> Result<Response, CanonicalError> {
    set_enabled(&state, &id, &auth, body, false).await
}

async fn set_enabled(
    state: &AppState,
    id: &str,
    auth: &crate::v3::api::Authenticated,
    body: Result<Json<EnabledRequest>, JsonRejection>,
    enabled: bool,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::require_admin(state, auth, denied).await?;
    let view = state.of(caller.tenant);
    let alerts = alerts(&view)?;
    let Json(request) = body.map_err(|error| AlertApiError::unreadable_body(&error))?;

    let id = parse_id(id)?;
    let rule = alerts
        .set_enabled(id, request.expected_revision, enabled)
        .await
        .map_err(alerts_error)?;
    let action = if enabled {
        Action::AlertEnabled
    } else {
        Action::AlertDisabled
    };
    audit_rule(&Audit::of_request(state, auth, caller), action, &rule);

    Ok(Json(rule_response(&rule)).into_response())
}

async fn list_notifications(
    Extension(state): Extension<Arc<AppState>>,
    Path(id): Path<String>,
    auth: crate::v3::api::Authenticated,
    Query(paged): Query<Paged>,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::require_admin(&state, &auth, denied).await?;
    let view = state.of(caller.tenant);
    let alerts = alerts(&view)?;

    let page = Page::parse(paged.limit, paged.offset).map_err(page_error)?;
    let id = parse_id(&id)?;

    let listed = alerts.notifications(id, page).await.map_err(alerts_error)?;
    let notifications: Vec<NotificationResponse> =
        listed.iter().map(notification_response).collect();

    Ok(Json(NotificationsPage {
        notifications,
        limit: page.limit(),
        offset: page.offset(),
    })
    .into_response())
}

async fn list_destinations(
    Extension(state): Extension<Arc<AppState>>,
    auth: crate::v3::api::Authenticated,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::require_admin(&state, &auth, denied).await?;
    let view = state.of(caller.tenant);
    let alerts = alerts(&view)?;

    let destinations: Vec<DestinationResponse> = alerts
        .destinations()
        .listed()
        .into_iter()
        .map(|(name, provider)| DestinationResponse {
            name: name.to_owned(),
            provider: provider.to_owned(),
        })
        .collect();

    Ok(Json(DestinationsResponse { destinations }).into_response())
}

#[cfg(test)]
mod tests;
