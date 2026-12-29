use std::collections::HashSet;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use super::schedules::HealthScheduleRequest;
pub(crate) use crate::domain::connector_schedules::dto::ScheduleOrigin;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SyncStatus {
    Pending,
    Running,
    Incomplete,
    Succeeded,
    Failed,
    Cancelled,
    Unknown,
}

impl SyncStatus {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "pending" => Self::Pending,
            "running" => Self::Running,
            "incomplete" => Self::Incomplete,
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => Self::Unknown,
        }
    }

    pub(crate) const FINISHED: [Self; 3] = [Self::Succeeded, Self::Failed, Self::Incomplete];

    pub(crate) const TERMINAL: [Self; 4] = [
        Self::Succeeded,
        Self::Failed,
        Self::Cancelled,
        Self::Incomplete,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Incomplete => "incomplete",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct InstanceKey {
    pub connector: String,
    pub tenant_id: String,
    pub source_id: String,
}

#[derive(Debug, Clone)]
pub(crate) struct LastSync {
    pub job_id: String,
    pub status: SyncStatus,
    pub started_at: Option<DateTime<Utc>>,
    pub job_updated_at: Option<DateTime<Utc>>,
    pub duration_ms: Option<u64>,
    pub records_reported: Option<u64>,
}

#[derive(Debug)]
pub(crate) enum RunOutcome {
    Configured,
    CheckFailed { reason: String },
}

#[derive(Debug)]
pub(crate) struct RunResult {
    pub instance: InstanceKey,
    pub revision: String,
    pub outcome: RunOutcome,
}

#[derive(Debug)]
pub(crate) struct ConnectorSummary {
    pub instance: InstanceKey,
    pub configured: bool,
    pub schedule: Option<AppliedSchedule>,
    pub last_sync: Option<LastSync>,
}

impl ConnectorSummary {
    fn last_activity(&self) -> Option<DateTime<Utc>> {
        let sync = self.last_sync.as_ref()?;
        sync.started_at.or(sync.job_updated_at)
    }
}

#[derive(Debug, Default)]
pub(crate) struct LedgerFacts {
    pub sealed_at: Option<DateTime<Utc>>,
    pub typical_read_interval_ms: Option<u64>,
    pub summaries: Vec<ConnectorSummary>,
    pub has_history: bool,
    pub removed: HashSet<InstanceKey>,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SyncFact {
    /// The mover's own job identity.
    pub job_id: String,
    /// The mover's own word for how the sync ended, or `unknown` where the
    /// recorded word was outside its documented vocabulary.
    pub status: String,
    /// Absent for a job the mover had not started.
    pub started_at: Option<String>,
    /// Absent for a job still in flight, and for one the mover gave no usable
    /// pair of stamps for. Never zero to mean absent.
    pub duration_ms: Option<u64>,
    /// What the mover states it moved. Absent where it reported no count at
    /// all, which is a different answer from a reported zero.
    pub records_reported: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AppliedSchedule {
    /// The non-empty list recorded from the instance's `CronWorkflow`.
    #[schema(min_items = 1)]
    pub crons: Vec<String>,
    /// Absent when the `CronWorkflow` uses the Argo controller's timezone.
    pub timezone: Option<String>,
    /// Where the applied schedule came from; absent when unrecorded or unknown.
    pub origin: Option<ScheduleOrigin>,
    /// Whether the recorded `CronWorkflow` is suspended.
    pub suspended: bool,
}

impl AppliedSchedule {
    pub(crate) fn from_record(
        crons: Vec<String>,
        timezone: String,
        origin: &str,
        suspended: bool,
    ) -> Option<Self> {
        if crons.is_empty() {
            return None;
        }

        let origin = match origin {
            "api" => Some(ScheduleOrigin::Api),
            "annotation" => Some(ScheduleOrigin::Annotation),
            "descriptor" => Some(ScheduleOrigin::Descriptor),
            "default" => Some(ScheduleOrigin::Default),
            _ => None,
        };
        Some(Self {
            crons,
            timezone: none_if_empty(timezone),
            origin,
            suspended,
        })
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ConnectorHealth {
    pub connector: String,
    /// The catalog title of the connector. The connector key when the catalog does not hold it.
    pub title: String,
    /// The caller's tenant. The summary holds only the rows of this tenant.
    pub tenant_id: String,
    /// The installation's own id within that tenant. Absent when the ledger row has no source id.
    pub source_id: Option<String>,
    /// The name of the instance in the instance list. A bundled connector has the name of its main
    /// instance. Absent when the instance list does not hold the instance.
    pub display_name: Option<String>,
    /// True for an instance that only an operator can change. A bundled connector has the value of
    /// its main instance. Absent when the instance list does not hold the instance.
    pub read_only: Option<bool>,
    /// The main connector that this connector comes with. The row of the main connector has the
    /// same `source_id`. Absent for a connector that does not come with another one, and when the
    /// instance list does not hold the instance.
    pub included_with: Option<String>,
    /// The instance list holds the connector. When that list cannot be read, the newest sealed
    /// snapshot decides.
    pub configured: bool,
    /// Applied schedule recorded on the newest sealed tick. Absent outside its
    /// configured set or when that row records no cron expressions.
    pub schedule: Option<AppliedSchedule>,
    pub(crate) schedule_request: Option<HealthScheduleRequest>,
    /// Absent for a configured connector that has never synced.
    pub last_sync: Option<SyncFact>,
    pub latest_run: Option<crate::domain::run_history::history::Run>,
    pub last_successful_run: Option<crate::domain::run_history::history::Run>,
    pub condition: Option<crate::domain::connector_status::Condition>,
    /// The status of the connector of this row. A bundled connector has a status of its own.
    /// Absent when it cannot be read or the instance list does not list the instance.
    pub status: Option<crate::domain::connector_status::Status>,
    /// The actions that the service accepts now. Absent when the status is absent. Empty when the
    /// connector has no sync `CronWorkflow`.
    pub actions: Option<Vec<crate::domain::connector_status::Action>>,
    #[serde(skip)]
    pub(crate) last_activity: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ConnectorHealthResponse {
    /// When this answer was computed. Dates the answer; `checked_at` dates the
    /// facts in it.
    pub as_of: String,
    /// When the mover was last read. Absent before the first sweep sealed.
    pub checked_at: Option<String>,
    /// The median gap between the recent sealed ticks. Measured, not
    /// configured — nothing on this path knows what cadence was intended.
    /// Absent where too few ticks are recorded to establish one.
    pub typical_read_interval_ms: Option<u64>,
    /// False when nothing has been recorded at all, so the page can say so
    /// instead of implying health.
    pub history_available: bool,
    pub sync_actions_available: bool,
    pub schedule_read_error: Option<String>,
    pub history_read_error: Option<String>,
    pub connectors: Vec<ConnectorHealth>,
}
impl toolkit::api::api_dto::ResponseApiDto for ConnectorHealthResponse {}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SyncHistoryResponse {
    pub connector: String,
    /// The caller's tenant. The window holds only the syncs of this tenant.
    pub tenant_id: String,
    /// The installation the window was narrowed to, echoed back. Absent when
    /// the window spans every instance of the connector in the tenant.
    pub source_id: Option<String>,
    /// A bounded window, newest first — not the full retained history.
    pub syncs: Vec<SyncFact>,
    pub runs: Vec<crate::domain::run_history::history::Run>,
    pub history_read_error: Option<String>,
    /// How many rows this window holds at most, so the page can say the list
    /// is a window rather than everything.
    pub window: u32,
}
impl toolkit::api::api_dto::ResponseApiDto for SyncHistoryResponse {}

impl ConnectorHealthResponse {
    pub(crate) fn from_facts(facts: LedgerFacts, as_of: DateTime<Utc>) -> Self {
        Self {
            as_of: stamp(as_of),
            schedule_read_error: None,
            history_read_error: None,
            checked_at: facts.sealed_at.map(stamp),
            typical_read_interval_ms: facts.typical_read_interval_ms,
            history_available: facts.has_history,
            sync_actions_available: false,
            connectors: facts.summaries.into_iter().map(Into::into).collect(),
        }
    }
}

impl SyncHistoryResponse {
    pub(crate) fn build(
        connector: String,
        tenant_id: String,
        source_id: Option<String>,
        syncs: Vec<LastSync>,
        window: u32,
    ) -> Self {
        Self {
            connector,
            tenant_id,
            source_id,
            runs: Vec::new(),
            history_read_error: None,
            syncs: syncs.into_iter().map(Into::into).collect(),
            window,
        }
    }
}

pub(crate) fn stamp(moment: DateTime<Utc>) -> String {
    moment.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn none_if_empty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

impl From<LastSync> for SyncFact {
    fn from(sync: LastSync) -> Self {
        Self {
            job_id: sync.job_id,
            status: sync.status.as_str().to_owned(),
            started_at: sync.started_at.map(stamp),
            duration_ms: sync.duration_ms,
            records_reported: sync.records_reported,
        }
    }
}

impl ConnectorHealth {
    pub(crate) fn is_removed(&self, removed: &HashSet<InstanceKey>) -> bool {
        !self.configured
            && self.source_id.as_ref().is_some_and(|source_id| {
                removed.contains(&InstanceKey {
                    connector: self.connector.clone(),
                    tenant_id: self.tenant_id.clone(),
                    source_id: source_id.clone(),
                })
            })
    }

    pub(crate) fn unrecorded(
        connector: String,
        tenant_id: String,
        source_id: Option<String>,
    ) -> Self {
        Self {
            title: connector.clone(),
            connector,
            tenant_id,
            source_id,
            display_name: None,
            read_only: None,
            included_with: None,
            configured: false,
            schedule: None,
            schedule_request: None,
            last_sync: None,
            latest_run: None,
            last_successful_run: None,
            condition: None,
            status: None,
            actions: None,
            last_activity: None,
        }
    }
}

impl From<ConnectorSummary> for ConnectorHealth {
    fn from(summary: ConnectorSummary) -> Self {
        let last_activity = summary.last_activity();
        let InstanceKey {
            connector,
            tenant_id,
            source_id,
        } = summary.instance;
        Self {
            configured: summary.configured,
            schedule: summary.schedule,
            last_sync: summary.last_sync.map(Into::into),
            last_activity,
            ..Self::unrecorded(connector, tenant_id, none_if_empty(source_id))
        }
    }
}
