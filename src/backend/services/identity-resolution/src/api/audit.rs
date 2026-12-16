use axum::http::HeaderMap;
use insight_audit::{Action, Outcome, Target};
use toolkit_security::SecurityContext;

use super::AppState;

pub(super) const ROLE: &str = "role";
pub(super) const PERSON_ROLE: &str = "person_role";
pub(super) const VISIBILITY: &str = "visibility";
pub(super) const PERSON: &str = "person";

// INVARIANT: `details` holds ids, account keys, names of catalogue objects and counts, never free text.
pub(super) fn record(
    state: &AppState,
    ctx: &SecurityContext,
    headers: &HeaderMap,
    action: Action,
    target: (&'static str, impl ToString),
    details: serde_json::Value,
) {
    record_outcome(
        state,
        ctx,
        headers,
        action,
        Outcome::Success,
        target,
        details,
    );
}

pub(super) fn record_outcome(
    state: &AppState,
    ctx: &SecurityContext,
    headers: &HeaderMap,
    action: Action,
    outcome: Outcome,
    target: (&'static str, impl ToString),
    details: serde_json::Value,
) {
    let (target_type, id) = target;
    state.audit.emit_request_outcome(
        ctx,
        insight_log_context::correlation_id(headers),
        action,
        outcome,
        Target::new(target_type, id.to_string()),
        details,
    );
}
