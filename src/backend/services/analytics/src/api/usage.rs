use serde::Deserialize;
use toolkit_canonical_errors::CanonicalError;
use toolkit_security::SecurityContext;

use insight_clickhouse::{Error, ScopedQuery};

use super::ADMIN_ONLY;
use super::error::UsageError;
use crate::domain::date_window::{self, Window, WindowError};

mod breakdowns;
mod ingest;
mod search;
mod sort;
mod summary;

pub use breakdowns::{
    UsageActionsResponse, UsagePagesResponse, UsagePeopleResponse, get_usage_actions,
    get_usage_pages, get_usage_people,
};
pub use ingest::{UsageIngestRequest, ingest_usage_events};
pub use summary::{UsageConfigResponse, UsageSummaryResponse, get_usage_config, get_usage_summary};

const TABLE: &str = "product_usage.usage_events";

const PAGE_VIEW: &str = "page_view";

const SESSION_START: &str = "session_start";

const NIL_UUID: &str = "00000000-0000-0000-0000-000000000000";

const WINDOW: &str =
    "insight_tenant_id = toUUID(?) AND toDate(ts) >= toDate(?) AND toDate(ts) <= toDate(?)";

const VISITS: &str = "uniqExactIf(session_id, session_id != '')";

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct UsageRangeQuery {
    /// Inclusive `YYYY-MM-DD` lower bound. Defaults to 30 days back.
    pub since: Option<String>,
    /// Inclusive `YYYY-MM-DD` upper bound. Defaults to today.
    pub until: Option<String>,
}

impl UsageRangeQuery {
    fn window(&self) -> Result<Window, CanonicalError> {
        parse_range(self.since.as_deref(), self.until.as_deref())
    }
}

fn parse_range(since: Option<&str>, until: Option<&str>) -> Result<Window, CanonicalError> {
    date_window::parse_window(since, until).map_err(range_violation)
}

fn range_violation(error: WindowError) -> CanonicalError {
    UsageError::invalid_argument()
        .with_field_violation(error.field(), error.description(), "INVALID")
        .create()
}

fn visitors() -> String {
    format!("uniqExactIf(person_id, person_id != toUUID('{NIL_UUID}'))")
}

#[derive(Debug)]
struct WindowBinds<'a> {
    ctx: &'a SecurityContext,
    tenant: String,
    since: String,
    until: String,
}

impl<'a> WindowBinds<'a> {
    fn new(ctx: &'a SecurityContext, window: &Window) -> Self {
        Self {
            ctx,
            tenant: ctx.subject_tenant_id().to_string(),
            since: window.since.to_string(),
            until: window.until.to_string(),
        }
    }

    fn query(&self, ch: &insight_clickhouse::Client, sql: &str) -> Result<ScopedQuery, Error> {
        Ok(ch
            .scoped(self.ctx)?
            .query(sql)?
            .bind(self.tenant.as_str())
            .bind(self.since.as_str())
            .bind(self.until.as_str()))
    }
}

fn admin_only() -> CanonicalError {
    UsageError::permission_denied()
        .with_reason(ADMIN_ONLY)
        .create()
}

fn read_error(error: impl std::fmt::Display) -> CanonicalError {
    if let Some(quota) = insight_clickhouse::QuotaExceeded::from_message(&error.to_string()) {
        return insight_http_retry_after::quota_refusal("usage read", quota.retry_after());
    }
    tracing::error!(error = %error, "usage summary query failed");
    CanonicalError::internal("failed to read usage").create()
}

#[cfg(test)]
mod tests;
