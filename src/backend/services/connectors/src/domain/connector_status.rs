use chrono::{DateTime, TimeDelta, Utc};
use serde::Serialize;

use crate::domain::connector_health::{RunOutcome, SyncStatus};

const CHECK_RESULT_LIMIT_SECS: i64 = 3600;
const REASON_MAX_CHARS: usize = 1000;
const CHECK_FAILED: &str = "The connection check failed.";
const CHECK_DID_NOT_RUN: &str =
    "The connection check did not run. Insight keeps trying. If this lasts, ask your operator.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum Status {
    /// No connection check result exists yet for the saved settings.
    Checking,
    Working,
    Failing {
        /// A plain sentence for the admin. Never holds a secret value.
        reason: String,
        #[serde(skip)]
        of: Failure,
    },
    Paused {
        cause: PauseCause,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = ConnectorAction)]
pub(crate) enum Action {
    SyncNow,
    Pause,
    Resume,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Decision {
    pub(crate) status: Status,
    pub(crate) actions: Vec<Action>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Job {
    Missing,
    Scheduled { suspended: bool },
}

pub(crate) fn decide(
    check: Check<'_>,
    job: Job,
    recorded: &[PauseCause],
    parts: &[Part<'_>],
    now: DateTime<Utc>,
) -> Decision {
    let pauses = pauses(job, recorded);
    let status = status(check, &pauses, parts, now);
    let actions = actions(&status, job, &pauses);
    Decision { status, actions }
}

fn pauses(job: Job, recorded: &[PauseCause]) -> Vec<PauseCause> {
    match job {
        Job::Scheduled { suspended: true } if recorded.is_empty() => vec![PauseCause::Operator],
        Job::Scheduled { .. } | Job::Missing => recorded.to_vec(),
    }
}

fn actions(status: &Status, job: Job, pauses: &[PauseCause]) -> Vec<Action> {
    match job {
        Job::Missing => Vec::new(),
        Job::Scheduled { .. } => {
            let sync_now = status.allows_sync().then_some(Action::SyncNow);
            sync_now.into_iter().chain([pause_action(pauses)]).collect()
        }
    }
}

fn pause_action(pauses: &[PauseCause]) -> Action {
    if resume_gate(pauses) {
        Action::Resume
    } else {
        Action::Pause
    }
}

pub(crate) fn resume_gate(causes: &[PauseCause]) -> bool {
    causes.contains(&PauseCause::Admin)
}

impl Status {
    fn allows_sync(&self) -> bool {
        match self {
            Self::Working
            | Self::Failing {
                of: Failure::Sync, ..
            } => true,
            Self::Checking
            | Self::Failing {
                of: Failure::Settings,
                ..
            }
            | Self::Paused { .. } => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    Settings,
    Sync,
}

/// `admin`: an admin paused the schedule and can resume it. `operator`: the operator paused the
/// schedule or suspended the tenant. `upgrade`: an upgrade paused the schedule, and the pause ends
/// without an action.
// INVARIANT: the declaration order is the order of precedence when several pauses hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PauseCause {
    Operator,
    Upgrade,
    Admin,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Check<'a> {
    Waiting {
        saved_at: DateTime<Utc>,
    },
    Failed {
        part: Option<&'a str>,
        reason: &'a str,
    },
    Passed,
}

impl<'a> Check<'a> {
    // INVARIANT: reconcile labels the sync job with a revision only after its check passed.
    pub(crate) fn of(
        result: Option<&'a RunOutcome>,
        applied: bool,
        saved_at: DateTime<Utc>,
    ) -> Self {
        match result {
            Some(RunOutcome::CheckFailed { reason }) => Self::Failed { part: None, reason },
            Some(RunOutcome::Configured) => Self::Passed,
            None if applied => Self::Passed,
            None => Self::Waiting { saved_at },
        }
    }

    // INVARIANT: a failure removes the label, so a label shows a later passed check. A bundled connector can use a
    // Secret that this service cannot read, so a missing result does not count after the limit.
    pub(crate) fn of_part(
        title: &'a str,
        result: Option<&'a RunOutcome>,
        label: Option<&str>,
        revision: &str,
        saved_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Self {
        match result {
            Some(RunOutcome::CheckFailed { reason }) if label.is_none() => Self::Failed {
                part: Some(title),
                reason,
            },
            None if label != Some(revision) && is_recent(saved_at, now) => {
                Self::Waiting { saved_at }
            }
            Some(RunOutcome::CheckFailed { .. } | RunOutcome::Configured) | None => Self::Passed,
        }
    }

    pub(crate) fn and(self, part: Self) -> Self {
        match (self, part) {
            (Self::Failed { .. }, _) | (_, Self::Passed) => self,
            (Self::Waiting { .. } | Self::Passed, Self::Waiting { .. } | Self::Failed { .. }) => {
                part
            }
        }
    }
}

fn is_recent(saved_at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    now - saved_at < TimeDelta::seconds(CHECK_RESULT_LIMIT_SECS)
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Part<'a> {
    pub(crate) bundled_title: Option<&'a str>,
    pub(crate) last_finished: Option<SyncStatus>,
}

fn status(
    check: Check<'_>,
    pauses: &[PauseCause],
    parts: &[Part<'_>],
    now: DateTime<Utc>,
) -> Status {
    match check {
        Check::Waiting { saved_at } if is_recent(saved_at, now) => Status::Checking,
        Check::Waiting { .. } => settings(CHECK_DID_NOT_RUN.to_owned()),
        Check::Failed { part, reason } => {
            let title = part.map_or_else(String::new, |title| format!("{title}: "));
            settings(title + &reported(reason))
        }
        Check::Passed => passed(pauses, parts),
    }
}

fn passed(pauses: &[PauseCause], parts: &[Part<'_>]) -> Status {
    if let Some(&cause) = pauses.iter().min() {
        return Status::Paused { cause };
    }
    parts
        .iter()
        .find_map(Part::failure)
        .map_or(Status::Working, |reason| Status::Failing {
            reason,
            of: Failure::Sync,
        })
}

impl Part<'_> {
    fn failure(&self) -> Option<String> {
        let outcome = match self.last_finished? {
            SyncStatus::Failed => "failed",
            SyncStatus::Incomplete => "did not finish",
            SyncStatus::Succeeded
            | SyncStatus::Pending
            | SyncStatus::Running
            | SyncStatus::Cancelled
            | SyncStatus::Unknown => return None,
        };
        Some(match self.bundled_title {
            Some(title) => format!("The last sync of {title} {outcome}."),
            None => format!("The last sync {outcome}."),
        })
    }
}

fn settings(reason: String) -> Status {
    Status::Failing {
        reason,
        of: Failure::Settings,
    }
}

fn reported(reason: &str) -> String {
    let reason = reason.trim();
    if reason.is_empty() {
        return CHECK_FAILED.to_owned();
    }
    reason.chars().take(REASON_MAX_CHARS).collect()
}

#[cfg(test)]
mod tests;
