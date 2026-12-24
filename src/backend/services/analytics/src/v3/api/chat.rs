use std::sync::Arc;

use axum::extract::Extension;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use insight_audit::{Action, Target};
use serde::{Deserialize, Serialize};
use toolkit::api::{OpenApiRegistry, OperationBuilder};
use toolkit_canonical_errors::{CanonicalError, resource_error};
use utoipa::ToSchema;

use super::AppState;
use super::audit::Audit;
use super::errors::ApiErrors;
use crate::v3::chat::{Ask, ChatError, Proposal, Turn};
use crate::v3::domain::assistant::DatasetSchemas;
use crate::v3::domain::definition::DefinitionKind;
use crate::v3::domain::query::metric_query::{MetricQuery, RunResult};
use crate::v3::domain::surfaces::{Arrival, ProposalError, StoredItem};

#[resource_error("gts.cf.insight.insight_v3_core.chat.v1~")]
struct ChatApiError;

impl ApiErrors for ChatApiError {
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
struct ChatRequest {
    message: String,
    /// The turns before this one. The service keeps no session, so the panel
    /// sends the thread back; without it the model answered a follow-up with
    /// no idea what came before it.
    #[serde(default)]
    history: Vec<Turn>,
}
impl toolkit::api::api_dto::RequestApiDto for ChatRequest {}

#[derive(Debug, Serialize)]
struct ChatAnswerResponse {
    reply: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<RunResult>,
}

#[derive(Debug, Serialize)]
struct ChatCreatedResponse {
    reply: String,
    created: Written,
    updated: Written,
}

#[derive(Debug, Default, Serialize)]
struct Written {
    metric: Option<WrittenOne>,
    widgets: Vec<WrittenOne>,
    dashboard: Option<WrittenOne>,
}

#[derive(Debug, Serialize)]
struct WrittenOne {
    id: String,
    name: String,
}

pub(crate) fn register_routes(
    router: Router,
    openapi: &dyn OpenApiRegistry,
    state: Arc<AppState>,
) -> Router {
    let chat = OperationBuilder::post("/v1/chat")
        .operation_id("insight_v3_core.chat")
        .summary("Answer a question from the data, or write metric/widget/dashboard definitions")
        .authenticated()
        .no_license_required()
        .exposed()
        .json_request::<ChatRequest>(openapi, "The chat message")
        .json_response(StatusCode::OK, "The model's reply")
        .error_400(openapi)
        .error_401(openapi)
        .error_403(openapi)
        .error_404(openapi)
        .error_429(openapi)
        .error_500(openapi)
        .error_504(openapi)
        .handler(handle_chat)
        .register(Router::new(), openapi)
        .layer(Extension(state));

    router.merge(chat)
}

async fn handle_chat(
    Extension(state): Extension<Arc<AppState>>,
    auth: crate::v3::api::Authenticated,
    request: Result<Json<ChatRequest>, JsonRejection>,
) -> Result<Response, CanonicalError> {
    let caller = crate::v3::api::require_admin(&state, &auth, || {
        ChatApiError::permission_denied()
            .with_reason(crate::v3::api::ADMIN_ONLY)
            .create()
    })
    .await?;
    let Json(request) = request.map_err(|error| ChatApiError::unreadable_body(&error))?;

    let view = state.of(caller.tenant);
    let briefing = view.assistant().briefing(caller).await;
    let schemas = DatasetSchemas::new(view.datasets(), view.store());
    let proposal = state
        .chat()
        .propose(&Ask {
            tenant: caller.tenant,
            message: &request.message,
            turns: &request.history,
            datasets: &briefing.datasets,
            catalogue: &briefing.catalogue,
            allowed: &briefing.allowed,
            schemas: &schemas,
            people: view.metrics().scope(),
        })
        .await
        .map_err(chat_error)?;

    match proposal {
        Proposal::Answer { reply, query } => {
            let queried = query
                .as_ref()
                .and_then(MetricQuery::dataset)
                .map(str::to_owned);
            let result = answered_with(&view, query).await?;
            let reply = match &result {
                Some(rows) if rows.rows.is_empty() => no_rows(queried.as_deref()),
                _ => reply,
            };

            Ok(Json(ChatAnswerResponse { reply, result }).into_response())
        }
        Proposal::Create {
            reply,
            metric,
            widgets,
            dashboard,
        } => {
            let stored = view
                .surfaces(caller)
                .store_proposal(metric, widgets, dashboard)
                .await
                .map_err(proposal_error)?;
            audit_stored(&Audit::of_request(&state, &auth, caller), &stored);
            let (created, updated) = reported(&stored);

            Ok(Json(ChatCreatedResponse {
                reply,
                created,
                updated,
            })
            .into_response())
        }
    }
}

fn audit_stored(audit: &Audit<'_>, stored: &[StoredItem]) {
    for item in stored {
        let action = match item.arrival {
            Arrival::Created => Action::DefinitionCreated,
            Arrival::Replaced => Action::DefinitionUpdated,
        };
        audit.emit(
            action,
            Target::new(item.kind.singular(), item.id.as_str()),
            serde_json::json!({ "name": item.name.as_str() }),
        );
    }
}

fn reported(stored: &[StoredItem]) -> (Written, Written) {
    let mut created = Written::default();
    let mut updated = Written::default();

    for item in stored {
        let reported = match item.arrival {
            Arrival::Created => &mut created,
            Arrival::Replaced => &mut updated,
        };
        let one = WrittenOne {
            id: item.id.as_str().to_owned(),
            name: item.name.as_str().to_owned(),
        };
        match item.kind {
            DefinitionKind::Metric => reported.metric = Some(one),
            DefinitionKind::Widget => reported.widgets.push(one),
            DefinitionKind::Dashboard => reported.dashboard = Some(one),
        }
    }

    (created, updated)
}

fn no_rows(table: Option<&str>) -> String {
    match table {
        Some(table) => format!("No data: that query returned no rows from {table}."),
        None => "No data: that query returned no rows.".to_owned(),
    }
}

async fn answered_with(
    view: &crate::v3::api::TenantState<'_>,
    query: Option<MetricQuery>,
) -> Result<Option<RunResult>, CanonicalError> {
    let Some(query) = query else {
        return Ok(None);
    };

    let answered = view
        .metric_runs()
        .answer(&query)
        .await
        .map_err(crate::v3::api::definitions::custom_error)?;

    Ok(Some(answered))
}

fn proposal_error(error: ProposalError) -> CanonicalError {
    match error {
        ProposalError::Name(source) => ChatApiError::definition_error(source),
        ProposalError::MalformedId { kind, raw } => ChatApiError::malformed_id(kind, &raw),
        ProposalError::Refused(source) => crate::v3::api::definitions::custom_error(source),
        ProposalError::Store(source) => ChatApiError::definition_store_error(source),
    }
}

fn chat_error(error: ChatError) -> CanonicalError {
    match error {
        ChatError::Json(source) => ChatApiError::invalid_argument()
            .with_field_violation("reply", source.to_string(), "INVALID")
            .create(),
        ChatError::Metric(source) => ChatApiError::invalid_argument()
            .with_field_violation("reply", source.to_string(), "INVALID")
            .create(),
        ChatError::UnknownDataset { .. } | ChatError::NoDataset { .. } => {
            ChatApiError::invalid_argument()
                .with_field_violation("query", error.to_string(), "INVALID")
                .create()
        }
        ChatError::TooManyLookups => {
            tracing::warn!("the model exhausted its schema lookups without answering");
            CanonicalError::internal("the model did not answer").create()
        }
        ChatError::EmptyCreate | ChatError::SharedName { .. } => ChatApiError::invalid_argument()
            .with_field_violation("reply", error.to_string(), "INVALID")
            .create(),
        ChatError::TokenRejected => {
            tracing::error!("the configured anthropic token was rejected upstream");
            CanonicalError::internal("chat is not configured correctly").create()
        }
        ChatError::Unavailable => {
            tracing::warn!("the model was unavailable");
            CanonicalError::internal("the model is unavailable right now").create()
        }
        ChatError::Timeout => {
            ChatApiError::deadline_exceeded("the model did not answer in time").create()
        }
        ChatError::Failed => {
            tracing::error!("the model call failed");
            CanonicalError::internal("chat failed").create()
        }
        ChatError::NoKey => {
            tracing::error!(
                "The assistant got a question, but the deployment has no Anthropic key."
            );
            CanonicalError::internal("the assistant is not configured on this instance").create()
        }
        ChatError::Disabled => {
            ChatApiError::not_found("AI assistance is not enabled for this tenant")
                .with_resource("ai_assist")
                .create()
        }
        ChatError::Busy => ChatApiError::resource_exhausted(
            "too many model calls in flight; try again in a moment",
        )
        .with_quota_violation("ai_calls", "this instance caps concurrent model calls")
        .create(),
    }
}

#[cfg(test)]
mod tests;
