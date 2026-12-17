use chrono::{DateTime, TimeDelta, Utc};

use super::{
    Action, CHECK_RESULT_LIMIT_SECS, Check, Decision, Failure, Part, PauseCause, Status, actions,
    pause_action, status,
};
use crate::domain::connector_health::{RunOutcome, SyncStatus};

const DID_NOT_RUN: &str =
    "The connection check did not run. Insight keeps trying. If this lasts, ask your operator.";
const REFUSED: &str = "GitHub refused the token: 401 Bad credentials.";

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp(1_797_000_000, 0).unwrap_or_default()
}

fn main(last_finished: Option<SyncStatus>) -> Part<'static> {
    Part {
        title: "Zoom",
        last_finished,
    }
}

fn bundled(last_finished: Option<SyncStatus>) -> Part<'static> {
    Part {
        title: "Zoom Joined Meetings",
        last_finished,
    }
}

fn failing(reason: &str, of: Failure) -> Status {
    Status::Failing {
        reason: reason.to_owned(),
        of,
    }
}

#[test]
fn without_a_result_for_the_saved_settings_the_check_runs_for_one_hour_then_fails() {
    let now = now();
    let limit = TimeDelta::seconds(CHECK_RESULT_LIMIT_SECS);
    let just_before = Check::Waiting {
        saved_at: now - limit + TimeDelta::seconds(1),
    };
    let at_the_limit = Check::Waiting {
        saved_at: now - limit,
    };

    for (check, expected) in [
        (just_before, Status::Checking),
        (at_the_limit, failing(DID_NOT_RUN, Failure::Settings)),
    ] {
        assert_eq!(status(check, &[], &[], now), expected, "{check:?}");
    }
}

#[test]
fn a_failed_check_shows_its_reason_and_hides_every_pause() {
    let now = now();
    let pauses = [PauseCause::Admin, PauseCause::Operator];
    let long = "é".repeat(1500);

    for (reason, expected) in [
        (REFUSED, REFUSED.to_owned()),
        ("  ", "The connection check failed.".to_owned()),
        (long.as_str(), "é".repeat(1000)),
    ] {
        let check = Check::Failed { reason };

        assert_eq!(
            status(check, &pauses, &[main(None)], now),
            failing(&expected, Failure::Settings),
            "should show: {expected:?}"
        );
    }
}

#[test]
fn a_check_without_a_result_hides_every_pause() {
    let now = now();
    let check = Check::Waiting { saved_at: now };

    assert_eq!(
        status(check, &[PauseCause::Admin], &[], now),
        Status::Checking
    );
}

#[test]
fn after_a_passed_check_the_pause_the_admin_cannot_lift_comes_first() {
    let now = now();

    for (pauses, cause) in [
        (vec![PauseCause::Admin], PauseCause::Admin),
        (
            vec![PauseCause::Admin, PauseCause::Upgrade],
            PauseCause::Upgrade,
        ),
        (
            vec![PauseCause::Admin, PauseCause::Upgrade, PauseCause::Operator],
            PauseCause::Operator,
        ),
        (
            vec![PauseCause::Upgrade, PauseCause::Operator],
            PauseCause::Operator,
        ),
    ] {
        let failed_sync = [main(Some(SyncStatus::Failed))];

        assert_eq!(
            status(Check::Passed, &pauses, &failed_sync, now),
            Status::Paused { cause },
            "{pauses:?}"
        );
    }
}

#[test]
fn after_a_passed_check_the_latest_finished_sync_of_each_part_decides() {
    let now = now();

    for (parts, expected) in [
        (vec![], Status::Working),
        (vec![main(None), bundled(None)], Status::Working),
        (vec![main(Some(SyncStatus::Succeeded))], Status::Working),
        (
            vec![main(Some(SyncStatus::Failed))],
            failing("The last sync of Zoom failed.", Failure::Sync),
        ),
        (
            vec![main(Some(SyncStatus::Incomplete))],
            failing("The last sync of Zoom did not finish.", Failure::Sync),
        ),
        (
            vec![
                main(Some(SyncStatus::Succeeded)),
                bundled(Some(SyncStatus::Failed)),
            ],
            failing(
                "The last sync of Zoom Joined Meetings failed.",
                Failure::Sync,
            ),
        ),
    ] {
        assert_eq!(
            status(Check::Passed, &[], &parts, now),
            expected,
            "{parts:?}"
        );
    }
}

#[test]
fn a_sync_that_did_not_finish_or_was_cancelled_never_decides() {
    let now = now();

    for skipped in [
        SyncStatus::Pending,
        SyncStatus::Running,
        SyncStatus::Cancelled,
        SyncStatus::Unknown,
    ] {
        let parts = [main(Some(skipped)), bundled(Some(SyncStatus::Succeeded))];

        assert_eq!(
            status(Check::Passed, &[], &parts, now),
            Status::Working,
            "{skipped:?}"
        );
    }
}

#[test]
fn the_check_takes_the_result_of_the_saved_revision_or_the_applied_label() {
    let now = now();
    let refused = RunOutcome::CheckFailed {
        reason: REFUSED.to_owned(),
    };

    for (result, applied, expected) in [
        (None, false, Status::Checking),
        (None, true, Status::Working),
        (Some(&RunOutcome::Configured), false, Status::Working),
        (Some(&refused), true, failing(REFUSED, Failure::Settings)),
    ] {
        let check = Check::of(result, applied, now);

        assert_eq!(
            status(check, &[], &[], now),
            expected,
            "{result:?} {applied}"
        );
    }
}

#[test]
fn the_api_serialises_the_status_as_a_tagged_union_without_the_failure_kind() {
    for (status, expected) in [
        (Status::Checking, serde_json::json!({"state": "checking"})),
        (Status::Working, serde_json::json!({"state": "working"})),
        (
            failing(REFUSED, Failure::Settings),
            serde_json::json!({"state": "failing", "reason": REFUSED}),
        ),
        (
            Status::Paused {
                cause: PauseCause::Operator,
            },
            serde_json::json!({"state": "paused", "cause": "operator"}),
        ),
    ] {
        assert_eq!(
            serde_json::to_value(&status).ok(),
            Some(expected),
            "{status:?}"
        );
    }
}

pub(crate) fn action_cases() -> Vec<(Status, Vec<PauseCause>, Vec<Action>)> {
    use Action::{Pause, Resume, SyncNow};
    use PauseCause::{Admin, Operator, Upgrade};

    let sync_failed = failing("The last sync of Zoom failed.", Failure::Sync);
    let check_failed = failing(REFUSED, Failure::Settings);
    let paused = |cause| Status::Paused { cause };
    vec![
        (Status::Working, vec![], vec![SyncNow, Pause]),
        (sync_failed, vec![], vec![SyncNow, Pause]),
        (Status::Checking, vec![], vec![Pause]),
        (Status::Checking, vec![Admin], vec![Resume]),
        (check_failed.clone(), vec![], vec![Pause]),
        (check_failed, vec![Admin], vec![Resume]),
        (paused(Admin), vec![Admin], vec![Resume]),
        (paused(Operator), vec![Operator], vec![Pause]),
        (paused(Operator), vec![Operator, Admin], vec![Resume]),
        (paused(Upgrade), vec![Upgrade], vec![Pause]),
        (paused(Upgrade), vec![Upgrade, Admin], vec![Resume]),
    ]
}

#[test]
fn sync_now_needs_a_working_status_and_resume_needs_an_admin_pause() {
    for (status, pauses, expected) in action_cases() {
        assert_eq!(actions(&status, &pauses), expected, "{status:?} {pauses:?}");
    }
}

#[test]
fn the_resume_gate_accepts_exactly_when_resume_is_listed() {
    for (status, pauses, listed) in action_cases() {
        assert_eq!(
            pause_action(&pauses) == Action::Resume,
            listed.contains(&Action::Resume),
            "{status:?} {pauses:?}"
        );
    }
}

#[test]
fn the_sync_now_gate_accepts_exactly_when_sync_now_is_listed() {
    for (status, pauses, _) in action_cases() {
        let decision = Decision {
            actions: actions(&status, &pauses),
            status,
        };

        assert_eq!(
            crate::domain::sync_actions::sync_gate(Some(&decision)).is_ok(),
            decision.actions.contains(&Action::SyncNow),
            "{decision:?}"
        );
    }
}
