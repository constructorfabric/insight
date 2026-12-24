use axum::http::request::Parts;
use insight_audit::{Action, Target};
use rmcp::model::CallToolResult;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use super::tools::{CustomSurfaces, refuse};
use crate::v3::api::TenantState;
use crate::v3::api::alerts::{
    PREVIEWS_BUSY, audit_rule, notification_response, preview_response, preview_turn,
    rule_response, shown, summary_response,
};
use crate::v3::api::audit::ALERT;
use crate::v3::domain::access::Caller;
use crate::v3::domain::alerts::RuleDraft;
use crate::v3::domain::alerts::rules::{AlertRules, AlertsError, PreviewDraft};
use crate::v3::domain::definition::Page;

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ListAlertsRequest {
    /// Text to look for in an alert's name or the metric it watches. Blank
    /// returns every alert.
    #[serde(default)]
    pub(crate) query: String,
    /// How many names to answer with: 1 to 200, 50 by default.
    pub(crate) limit: Option<u64>,
    /// How many names to skip, for the page after the first.
    pub(crate) offset: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct AlertIdRequest {
    /// The alert's id, as `create_alert` and `list_alerts` answer it.
    pub(crate) id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct CreateAlertRequest {
    /// The rule.
    pub(crate) rule: RuleDraft,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct UpdateAlertRequest {
    /// The alert's id.
    pub(crate) id: String,
    /// The whole rule as it should be, with `expected_revision` set to the
    /// revision `get_alert` answered.
    pub(crate) rule: RuleDraft,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct PreviewAlertRequest {
    /// The metric, window and condition to check, as a rule names them.
    pub(crate) draft: PreviewDraft,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct SetAlertEnabledRequest {
    /// The alert's id.
    pub(crate) id: String,
    /// Whether checks should run.
    pub(crate) enabled: bool,
    /// The revision this expects to change, from `get_alert`.
    pub(crate) expected_revision: u32,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct AlertNotificationsRequest {
    /// The alert's id.
    pub(crate) id: String,
    /// How many to answer with: 1 to 200, 50 by default.
    pub(crate) limit: Option<u64>,
    /// How many to skip, newest first.
    pub(crate) offset: Option<u64>,
}

impl CustomSurfaces {
    pub(crate) async fn alerts_list(
        &self,
        parts: &Parts,
        request: ListAlertsRequest,
    ) -> CallToolResult {
        let view = match self.view_of(parts) {
            Ok(view) => view,
            Err(refusal) => return refusal,
        };
        let alerts = match alerts_of(&view) {
            Ok(alerts) => alerts,
            Err(refusal) => return refusal,
        };
        let page = match Page::parse(request.limit, request.offset) {
            Ok(page) => page,
            Err(error) => return refuse(&error.to_string()),
        };

        match alerts.page(&request.query, page).await {
            Ok(found) => {
                let listed: Vec<serde_json::Value> = found
                    .alerts
                    .iter()
                    .map(|summary| {
                        serde_json::to_value(summary_response(summary))
                            .unwrap_or(serde_json::Value::Null)
                    })
                    .collect();

                CallToolResult::structured(json!({
                    "alerts": listed,
                    "total": found.total,
                    "limit": page.limit(),
                    "offset": page.offset(),
                }))
            }
            Err(error) => alerts_error(&error),
        }
    }

    pub(crate) async fn alerts_preview(
        &self,
        parts: &Parts,
        request: PreviewAlertRequest,
    ) -> CallToolResult {
        let view = match self.view_of(parts) {
            Ok(view) => view,
            Err(refusal) => return refusal,
        };
        let alerts = match alerts_of(&view) {
            Ok(alerts) => alerts,
            Err(refusal) => return refusal,
        };

        // INVARIANT: the turn is held until the preview answers; it is what
        // caps concurrent previews, shared with the API.
        let Some(_turn) = preview_turn(self.state()).await else {
            return refuse(PREVIEWS_BUSY);
        };
        match alerts.preview(&request.draft).await {
            Ok(outcome) => structured(&preview_response(&outcome)),
            Err(error) => alerts_error(&error),
        }
    }

    pub(crate) async fn alerts_get(
        &self,
        parts: &Parts,
        request: AlertIdRequest,
    ) -> CallToolResult {
        let view = match self.view_of(parts) {
            Ok(view) => view,
            Err(refusal) => return refusal,
        };
        let alerts = match alerts_of(&view) {
            Ok(alerts) => alerts,
            Err(refusal) => return refusal,
        };
        let id = match parse_id(&request.id) {
            Ok(id) => id,
            Err(refusal) => return refusal,
        };

        match alerts.get(id).await {
            Ok(rule) => structured(&rule_response(&rule)),
            Err(error) => alerts_error(&error),
        }
    }

    pub(crate) async fn alerts_create(
        &self,
        parts: &Parts,
        request: CreateAlertRequest,
    ) -> CallToolResult {
        let view = match self.view_of(parts) {
            Ok(view) => view,
            Err(refusal) => return refusal,
        };
        let alerts = match alerts_of(&view) {
            Ok(alerts) => alerts,
            Err(refusal) => return refusal,
        };
        let caller = match caller(parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };

        match alerts.create(&request.rule, None).await {
            Ok(rule) => {
                tracing::info!(caller = %caller.person, alert_id = %shown(rule.id), "alert created over MCP");
                audit_rule(&self.audit(parts, caller), Action::AlertCreated, &rule);
                structured(&rule_response(&rule))
            }
            Err(error) => alerts_error(&error),
        }
    }

    pub(crate) async fn alerts_update(
        &self,
        parts: &Parts,
        request: UpdateAlertRequest,
    ) -> CallToolResult {
        let view = match self.view_of(parts) {
            Ok(view) => view,
            Err(refusal) => return refusal,
        };
        let alerts = match alerts_of(&view) {
            Ok(alerts) => alerts,
            Err(refusal) => return refusal,
        };
        let caller = match caller(parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let id = match parse_id(&request.id) {
            Ok(id) => id,
            Err(refusal) => return refusal,
        };

        match alerts.replace(id, &request.rule, None).await {
            Ok(rule) => {
                tracing::info!(caller = %caller.person, alert_id = %shown(rule.id), revision = rule.revision, "alert replaced over MCP");
                audit_rule(&self.audit(parts, caller), Action::AlertUpdated, &rule);
                structured(&rule_response(&rule))
            }
            Err(error) => alerts_error(&error),
        }
    }

    pub(crate) async fn alerts_set_enabled(
        &self,
        parts: &Parts,
        request: SetAlertEnabledRequest,
    ) -> CallToolResult {
        let view = match self.view_of(parts) {
            Ok(view) => view,
            Err(refusal) => return refusal,
        };
        let alerts = match alerts_of(&view) {
            Ok(alerts) => alerts,
            Err(refusal) => return refusal,
        };
        let caller = match caller(parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let id = match parse_id(&request.id) {
            Ok(id) => id,
            Err(refusal) => return refusal,
        };

        match alerts
            .set_enabled(id, request.expected_revision, request.enabled)
            .await
        {
            Ok(rule) => {
                tracing::info!(caller = %caller.person, alert_id = %shown(rule.id), enabled = rule.enabled, "alert enabled state set over MCP");
                let action = if rule.enabled {
                    Action::AlertEnabled
                } else {
                    Action::AlertDisabled
                };
                audit_rule(&self.audit(parts, caller), action, &rule);
                structured(&rule_response(&rule))
            }
            Err(error) => alerts_error(&error),
        }
    }

    pub(crate) async fn alerts_delete(
        &self,
        parts: &Parts,
        request: AlertIdRequest,
    ) -> CallToolResult {
        let view = match self.view_of(parts) {
            Ok(view) => view,
            Err(refusal) => return refusal,
        };
        let alerts = match alerts_of(&view) {
            Ok(alerts) => alerts,
            Err(refusal) => return refusal,
        };
        let caller = match caller(parts) {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        };
        let id = match parse_id(&request.id) {
            Ok(id) => id,
            Err(refusal) => return refusal,
        };

        match alerts.delete(id).await {
            Ok(()) => {
                tracing::info!(caller = %caller.person, alert_id = %shown(id), "alert deleted over MCP");
                self.audit(parts, caller).emit(
                    Action::AlertDeleted,
                    Target::new(ALERT, id.to_string()),
                    json!({}),
                );
                CallToolResult::structured(json!({"deleted": request.id}))
            }
            Err(error) => alerts_error(&error),
        }
    }

    pub(crate) async fn alerts_notifications(
        &self,
        parts: &Parts,
        request: AlertNotificationsRequest,
    ) -> CallToolResult {
        let view = match self.view_of(parts) {
            Ok(view) => view,
            Err(refusal) => return refusal,
        };
        let alerts = match alerts_of(&view) {
            Ok(alerts) => alerts,
            Err(refusal) => return refusal,
        };
        let id = match parse_id(&request.id) {
            Ok(id) => id,
            Err(refusal) => return refusal,
        };
        let page = match Page::parse(request.limit, request.offset) {
            Ok(page) => page,
            Err(error) => return refuse(&error.to_string()),
        };

        match alerts.notifications(id, page).await {
            Ok(listed) => {
                let notifications: Vec<serde_json::Value> = listed
                    .iter()
                    .map(|notification| {
                        serde_json::to_value(notification_response(notification))
                            .unwrap_or(serde_json::Value::Null)
                    })
                    .collect();

                CallToolResult::structured(json!({
                    "notifications": notifications,
                    "limit": page.limit(),
                    "offset": page.offset(),
                }))
            }
            Err(error) => alerts_error(&error),
        }
    }

    pub(crate) fn alerts_destinations(&self, parts: &Parts) -> CallToolResult {
        let view = match self.view_of(parts) {
            Ok(view) => view,
            Err(refusal) => return refusal,
        };
        let alerts = match alerts_of(&view) {
            Ok(alerts) => alerts,
            Err(refusal) => return refusal,
        };
        let destinations: Vec<serde_json::Value> = alerts
            .destinations()
            .listed()
            .into_iter()
            .map(|(name, provider)| json!({"name": name, "provider": provider}))
            .collect();

        CallToolResult::structured(json!({ "destinations": destinations }))
    }
}

fn caller(parts: &Parts) -> Result<Caller, CallToolResult> {
    super::tools::subject(parts).map_err(|_| refuse("only an administrator writes alerts"))
}

fn parse_id(raw: &str) -> Result<uuid::Uuid, CallToolResult> {
    uuid::Uuid::parse_str(raw.trim()).map_err(|_| refuse(&format!("no alert has the id `{raw}`")))
}

fn structured<T: serde::Serialize>(value: &T) -> CallToolResult {
    match serde_json::to_value(value) {
        Ok(value) => CallToolResult::structured(value),
        Err(error) => {
            tracing::error!(%error, "an alert could not be encoded");
            refuse("the alert could not be encoded")
        }
    }
}

fn alerts_of<'a>(view: &'a TenantState<'_>) -> Result<AlertRules<'a>, CallToolResult> {
    view.alerts()
        .ok_or_else(|| refuse("alerts are not enabled on this installation"))
}

fn alerts_error(error: &AlertsError) -> CallToolResult {
    if error.is_about_the_caller() {
        return refuse(&error.to_string());
    }

    tracing::error!(%error, "an alert tool call failed");

    refuse("the request could not be completed")
}
