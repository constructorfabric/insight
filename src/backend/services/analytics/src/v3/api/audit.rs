use axum::http::request::Parts;
use insight_audit::{Action, Actor, Emitter, Event, Impersonator, Outcome, Target};

use super::{AppState, Authenticated};
use crate::v3::domain::access::{Caller, TenantId};

pub(crate) const SERVICE: &str = "insight-v3-core";

pub(crate) const FOLDER: &str = "folder";
pub(crate) const DASHBOARD: &str = "dashboard";
pub(crate) const METRIC: &str = "metric";
pub(crate) const DATASET: &str = "dataset";
pub(crate) const ALERT: &str = "alert";
pub(crate) const SCORING_CONFIG: &str = "scoring_config";
pub(crate) const SCORING_RUN: &str = "scoring_run";
pub(crate) const SCORING_ROLE: &str = "scoring_role";
pub(crate) const PERSON_ROLE: &str = "person_role";

// SAFETY: the tenant and the actor come from the verified caller, never from
// the request body.
#[derive(Debug)]
pub(crate) struct Audit<'a> {
    emitter: &'a Emitter,
    tenant: TenantId,
    actor: Actor,
    impersonator: Option<Impersonator>,
    request_id: Option<String>,
}

impl<'a> Audit<'a> {
    pub(crate) fn of_request(state: &'a AppState, auth: &Authenticated, caller: Caller) -> Self {
        Self {
            emitter: state.audit(),
            tenant: caller.tenant,
            actor: Actor::from_context(auth.context()),
            impersonator: Impersonator::from_context(auth.context()),
            request_id: Some(auth.request_id().to_owned()).filter(|id| !id.is_empty()),
        }
    }

    pub(crate) fn of_mcp(state: &'a AppState, parts: &Parts, caller: Caller) -> Self {
        let request_id = insight_log_context::correlation_id(&parts.headers);
        Self {
            emitter: state.audit(),
            tenant: caller.tenant,
            actor: Actor::person(caller.person.to_string()),
            impersonator: None,
            request_id: Some(request_id.to_owned()).filter(|id| !id.is_empty()),
        }
    }

    pub(crate) fn of_service(state: &'a AppState, tenant: TenantId) -> Self {
        Self {
            emitter: state.audit(),
            tenant,
            actor: Actor::service(SERVICE),
            impersonator: None,
            request_id: None,
        }
    }

    // INVARIANT: call it only after the write succeeded.
    pub(crate) fn emit(&self, action: Action, target: Target, details: serde_json::Value) {
        self.emitter.emit_for(self.tenant.uuid(), |tenant| {
            let event = Event::new(tenant, action, Outcome::Success, self.actor.clone(), target)
                .impersonator(self.impersonator.clone())
                .details(details);
            match &self.request_id {
                Some(request_id) => event.request_id(request_id),
                None => event,
            }
        });
    }
}

#[cfg(test)]
mod tests;
