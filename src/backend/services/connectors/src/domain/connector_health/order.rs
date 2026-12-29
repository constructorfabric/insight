use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};

use super::model::{ConnectorHealth, SyncStatus};
use crate::domain::connector_catalog::ConnectorCatalog;
use crate::domain::connector_status::Connection;
use crate::domain::run_history::history::{Run, RunStage};

const RESPONSE_ROW_LIMIT: usize = 500;

// INVARIANT: the declaration order is the order of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    ConnectionFailed,
    SyncFailed,
    Synced,
    NeverSynced,
    NotConfigured,
}

pub(crate) fn order(
    rows: Vec<ConnectorHealth>,
    checked_at: Option<DateTime<Utc>>,
    catalog: &ConnectorCatalog,
) -> Vec<ConnectorHealth> {
    let mut by_main: BTreeMap<(String, Option<String>), Vec<ConnectorHealth>> = BTreeMap::new();
    for row in rows {
        let main = catalog
            .main_of(&row.connector)
            .map_or(&row.connector, |main| &main.name);
        let key = (main.clone(), row.source_id.clone());
        by_main.entry(key).or_default().push(row);
    }

    let mut groups: Vec<Vec<ConnectorHealth>> = by_main
        .into_iter()
        .map(|((main, _), mut rows)| {
            rows.sort_by_cached_key(|row| (row.connector != main, row.connector.clone()));
            rows
        })
        .collect();
    groups.sort_by_cached_key(|rows| {
        let worst = rows.iter().map(|row| rank(row, checked_at)).min();
        let newest = rows.iter().filter_map(activity).max();
        (worst, Reverse(newest))
    });

    let mut ordered: Vec<ConnectorHealth> = groups.into_iter().flatten().collect();
    if ordered.len() > RESPONSE_ROW_LIMIT {
        tracing::warn!(
            limit = RESPONSE_ROW_LIMIT,
            held = ordered.len(),
            "The connector health answer is over its row limit. The last rows are left out."
        );
        ordered.truncate(RESPONSE_ROW_LIMIT);
    }
    ordered
}

fn rank(row: &ConnectorHealth, checked_at: Option<DateTime<Utc>>) -> Rank {
    let connection = row
        .condition
        .as_ref()
        .map(|condition| &condition.connection);
    if matches!(connection, Some(Connection::Failed { .. })) {
        return Rank::ConnectionFailed;
    }
    shown(row, checked_at)
}

// INVARIANT: the page picks the shown state by the same rule. Both sides test it with
// tests/fixtures/connector-shown-states.json.
fn shown(row: &ConnectorHealth, checked_at: Option<DateTime<Utc>>) -> Rank {
    if let Some(run) = &row.latest_run {
        let failed = run_failed(run);
        let active = run.finished_at.is_none() && !failed;
        let is_newer = checked_at.is_none_or(|checked_at| run.started_at > checked_at);
        if row.configured || active || is_newer {
            return if failed {
                Rank::SyncFailed
            } else {
                Rank::Synced
            };
        }
    }
    if !row.configured {
        return Rank::NotConfigured;
    }
    let Some(sync) = &row.last_sync else {
        return Rank::NeverSynced;
    };
    match SyncStatus::parse(&sync.status) {
        SyncStatus::Failed | SyncStatus::Incomplete => Rank::SyncFailed,
        SyncStatus::Pending
        | SyncStatus::Running
        | SyncStatus::Succeeded
        | SyncStatus::Cancelled
        | SyncStatus::Unknown => Rank::Synced,
    }
}

fn run_failed(run: &Run) -> bool {
    let failure = latest_attempts(&run.stages).rfind(|stage| {
        is_failure(&stage.status)
            && stage
                .finished_at
                .is_none_or(|finished_at| finished_at >= run.execution_started_at)
    });
    is_failure(&run.status) || failure.is_some_and(|stage| stage.status != "failed")
}

fn is_failure(status: &str) -> bool {
    matches!(status, "failed" | "not_started" | "wait_timeout")
}

fn latest_attempts(stages: &[RunStage]) -> impl DoubleEndedIterator<Item = &RunStage> {
    let latest: HashMap<&str, u32> = stages.iter().fold(HashMap::new(), |mut latest, stage| {
        let attempt = latest.entry(stage.stage.as_str()).or_default();
        *attempt = stage.attempt.max(*attempt);
        latest
    });
    stages.iter().filter(move |stage| {
        stage.stage != "connector-checks"
            && latest.get(stage.stage.as_str()) == Some(&stage.attempt)
    })
}

fn activity(row: &ConnectorHealth) -> Option<DateTime<Utc>> {
    row.latest_run
        .as_ref()
        .map(|run| run.started_at)
        .or(row.last_activity)
}

#[cfg(test)]
mod tests;
