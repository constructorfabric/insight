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
    },
    Paused {
        cause: PauseCause,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[schema(as = ConnectorCondition)]
pub(crate) struct Condition {
    pub(crate) connection: Connection,
    pub(crate) pause: Option<PauseCause>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
#[schema(as = ConnectorConnection)]
pub(crate) enum Connection {
    Confirmed,
    Checking,
    Failed {
        reason: String,
        part: Option<String>,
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
    pub(crate) condition: Condition,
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
    let connection = connection(check, now);
    let condition = Condition {
        pause: pause(&connection, job, recorded),
        connection,
    };
    Decision {
        status: status(&condition, parts),
        actions: actions(&condition, job, recorded),
        condition,
    }
}

// INVARIANT: reconcile suspends the sync job after a failed check, and that is not a pause.
fn pause(connection: &Connection, job: Job, recorded: &[PauseCause]) -> Option<PauseCause> {
    let by_hand = *connection == Connection::Confirmed && job == Job::Scheduled { suspended: true };
    recorded
        .iter()
        .copied()
        .min()
        .or(by_hand.then_some(PauseCause::Operator))
}

fn actions(condition: &Condition, job: Job, recorded: &[PauseCause]) -> Vec<Action> {
    match job {
        Job::Missing => Vec::new(),
        Job::Scheduled { .. } => {
            let sync_now = condition.allows_sync().then_some(Action::SyncNow);
            sync_now
                .into_iter()
                .chain([pause_action(recorded)])
                .collect()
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

impl Condition {
    fn allows_sync(&self) -> bool {
        self.connection == Connection::Confirmed && self.pause.is_none()
    }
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

fn connection(check: Check<'_>, now: DateTime<Utc>) -> Connection {
    match check {
        Check::Waiting { saved_at } if is_recent(saved_at, now) => Connection::Checking,
        Check::Waiting { .. } => Connection::Failed {
            reason: CHECK_DID_NOT_RUN.to_owned(),
            part: None,
        },
        Check::Failed { part, reason } => Connection::Failed {
            reason: reported(reason),
            part: part.map(str::to_owned),
        },
        Check::Passed => Connection::Confirmed,
    }
}

fn status(condition: &Condition, parts: &[Part<'_>]) -> Status {
    match (&condition.connection, condition.pause) {
        (Connection::Checking, _) => Status::Checking,
        (Connection::Failed { reason, part }, _) => Status::Failing {
            reason: match part {
                Some(title) => format!("{title}: {reason}"),
                None => reason.clone(),
            },
        },
        (Connection::Confirmed, Some(cause)) => Status::Paused { cause },
        (Connection::Confirmed, None) => parts
            .iter()
            .find_map(Part::failure)
            .map_or(Status::Working, |reason| Status::Failing { reason }),
    }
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

fn reported(reason: &str) -> String {
    let reason = reason.trim();
    if reason.is_empty() {
        return CHECK_FAILED.to_owned();
    }
    reason.chars().take(REASON_MAX_CHARS).collect()
}

#[cfg(test)]
mod tests;
