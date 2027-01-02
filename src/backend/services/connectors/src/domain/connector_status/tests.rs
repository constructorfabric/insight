use chrono::{DateTime, TimeDelta, Utc};

use super::{
    Action, Check, Condition, Connection, Job, Part, PauseCause, Status, decide, resume_gate,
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
        bundled_title: None,
        last_finished,
    }
}

fn bundled(last_finished: Option<SyncStatus>) -> Part<'static> {
    Part {
        bundled_title: Some("Zoom Joined Meetings"),
        last_finished,
    }
}

fn failing(reason: &str) -> Status {
    Status::Failing {
        reason: reason.to_owned(),
    }
}

fn status(
    check: Check<'_>,
    pauses: &[PauseCause],
    parts: &[Part<'_>],
    now: DateTime<Utc>,
) -> Status {
    decide(check, SCHEDULED, pauses, parts, now).status
}

#[test]
fn without_a_result_for_the_saved_settings_the_check_runs_for_one_hour_then_fails() {
    let now = now();
    let one_hour_ago = DateTime::from_timestamp(1_796_996_400, 0).unwrap_or_default();
    let just_before = Check::Waiting {
        saved_at: one_hour_ago + TimeDelta::seconds(1),
    };
    let at_the_limit = Check::Waiting {
        saved_at: one_hour_ago,
    };

    for (check, expected) in [
        (just_before, Status::Checking),
        (at_the_limit, failing(DID_NOT_RUN)),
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
        let check = Check::Failed { part: None, reason };

        assert_eq!(
            status(check, &pauses, &[main(None)], now),
            failing(&expected),
            "should show: {expected:?}"
        );
    }
}

const STOPPED: Status = Status::Paused {
    cause: PauseCause::Operator,
};

fn of_parts(
    main: Check<'_>,
    results: &[Option<RunOutcome>; 2],
    label: Option<&str>,
    saved_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Status {
    let first = Check::of_part("First", results[0].as_ref(), label, "7", saved_at, now);
    let second = Check::of_part("Second", results[1].as_ref(), label, "7", saved_at, now);
    status(
        main.and(first).and(second),
        &[PauseCause::Operator],
        &[],
        now,
    )
}

fn refused(reason: &str) -> RunOutcome {
    RunOutcome::CheckFailed {
        reason: reason.to_owned(),
    }
}

const PASSED: Option<RunOutcome> = Some(RunOutcome::Configured);

#[test]
fn the_first_failed_check_of_a_bundle_gives_the_status_and_names_a_bundled_connector() {
    let now = now();
    let main_failed = Check::Failed {
        part: None,
        reason: REFUSED,
    };
    let waiting = Check::Waiting { saved_at: now };

    for (main, results, expected) in [
        (main_failed, [Some(refused("Other.")), None], REFUSED),
        (
            Check::Passed,
            [Some(refused("One.")), Some(refused("Two."))],
            "First: One.",
        ),
        (Check::Passed, [None, Some(refused("Two."))], "Second: Two."),
        (waiting, [PASSED, Some(refused("Two."))], "Second: Two."),
        (
            Check::Passed,
            [PASSED, Some(refused("  "))],
            "Second: The connection check failed.",
        ),
    ] {
        assert_eq!(
            of_parts(main, &results, None, now, now),
            failing(expected),
            "{main:?} with {results:?}"
        );
    }
    assert_eq!(
        of_parts(
            Check::Passed,
            &[Some(refused("One.")), None],
            Some("8"),
            now - TimeDelta::hours(1),
            now
        ),
        STOPPED,
        "a label shows a later passed check"
    );
}

#[test]
fn a_bundle_checks_until_every_part_has_a_result_for_at_most_one_hour() {
    let now = now();
    let recent = now - TimeDelta::minutes(59);
    let old = now - TimeDelta::hours(1);

    for (second, label, saved_at, expected) in [
        (None, None, recent, Status::Checking),
        (None, Some("6"), recent, Status::Checking),
        (None, Some("7"), recent, STOPPED),
        (None, None, old, STOPPED),
        (PASSED, None, recent, STOPPED),
    ] {
        let results = [PASSED, second];
        assert_eq!(
            of_parts(Check::Passed, &results, label, saved_at, now),
            expected,
            "{results:?} with the label {label:?}, saved at {saved_at}"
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
            failing("The last sync failed."),
        ),
        (
            vec![main(Some(SyncStatus::Incomplete))],
            failing("The last sync did not finish."),
        ),
        (
            vec![
                main(Some(SyncStatus::Succeeded)),
                bundled(Some(SyncStatus::Failed)),
            ],
            failing("The last sync of Zoom Joined Meetings failed."),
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
        (Some(&refused), true, failing(REFUSED)),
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
fn the_api_serialises_the_status_as_a_tagged_union() {
    for (status, expected) in [
        (Status::Checking, serde_json::json!({"state": "checking"})),
        (Status::Working, serde_json::json!({"state": "working"})),
        (
            failing(REFUSED),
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

const SCHEDULED: Job = Job::Scheduled { suspended: false };

type ActionCase = (
    Check<'static>,
    Option<SyncStatus>,
    Vec<PauseCause>,
    Vec<Action>,
);

fn action_cases(now: DateTime<Utc>) -> Vec<ActionCase> {
    use Action::{Pause, Resume, SyncNow};
    use Check::Passed;
    use PauseCause::{Admin, Operator, Upgrade};

    let waiting = Check::Waiting { saved_at: now };
    let refused = Check::Failed {
        part: None,
        reason: REFUSED,
    };
    let failed = Some(SyncStatus::Failed);
    vec![
        (Passed, None, vec![], vec![SyncNow, Pause]),
        (Passed, failed, vec![], vec![SyncNow, Pause]),
        (waiting, None, vec![], vec![Pause]),
        (waiting, None, vec![Admin], vec![Resume]),
        (refused, None, vec![], vec![Pause]),
        (refused, None, vec![Admin], vec![Resume]),
        (Passed, None, vec![Admin], vec![Resume]),
        (Passed, None, vec![Operator], vec![Pause]),
        (Passed, None, vec![Operator, Admin], vec![Resume]),
        (Passed, None, vec![Upgrade], vec![Pause]),
        (Passed, None, vec![Upgrade, Admin], vec![Resume]),
    ]
}

#[test]
fn sync_now_needs_a_confirmed_connection_without_a_pause_and_resume_needs_an_admin_pause() {
    let now = now();

    for (check, last_sync, pauses, expected) in action_cases(now) {
        assert_eq!(
            decide(check, SCHEDULED, &pauses, &[main(last_sync)], now).actions,
            expected,
            "{check:?} {last_sync:?} {pauses:?}"
        );
    }
}

fn checks(now: DateTime<Utc>) -> [(Check<'static>, Vec<Part<'static>>); 5] {
    let two_hours_ago = now - TimeDelta::hours(2);
    [
        (Check::Waiting { saved_at: now }, vec![]),
        (
            Check::Waiting {
                saved_at: two_hours_ago,
            },
            vec![],
        ),
        (
            Check::Failed {
                part: None,
                reason: REFUSED,
            },
            vec![],
        ),
        (Check::Passed, vec![main(Some(SyncStatus::Succeeded))]),
        (Check::Passed, vec![main(Some(SyncStatus::Failed))]),
    ]
}

const JOBS: [Job; 3] = [
    Job::Missing,
    Job::Scheduled { suspended: false },
    Job::Scheduled { suspended: true },
];

fn recorded_pauses() -> [Vec<PauseCause>; 5] {
    use PauseCause::{Admin, Operator, Upgrade};

    [
        vec![],
        vec![Admin],
        vec![Operator],
        vec![Upgrade],
        vec![Upgrade, Admin],
    ]
}

#[test]
fn a_connector_without_a_sync_job_has_no_schedule_actions_and_the_same_status() {
    let now = now();

    for (check, parts) in checks(now) {
        for recorded in recorded_pauses() {
            let without = decide(check, Job::Missing, &recorded, &parts, now);
            let with = decide(
                check,
                Job::Scheduled { suspended: false },
                &recorded,
                &parts,
                now,
            );

            assert_eq!(without.actions, [], "{check:?} {recorded:?}");
            assert_eq!(without.status, with.status, "{check:?} {recorded:?}");
        }
    }
}

#[test]
fn a_job_suspended_without_a_recorded_pause_is_an_operator_pause() {
    use Action::{Pause, Resume, SyncNow};
    use PauseCause::{Admin, Operator, Upgrade};

    let now = now();
    let parts = [main(Some(SyncStatus::Succeeded))];
    let paused = |cause| Status::Paused { cause };

    for (suspended, recorded, status, actions) in [
        (false, vec![], Status::Working, vec![SyncNow, Pause]),
        (true, vec![], paused(Operator), vec![Pause]),
        (true, vec![Admin], paused(Admin), vec![Resume]),
        (true, vec![Upgrade], paused(Upgrade), vec![Pause]),
    ] {
        let job = Job::Scheduled { suspended };

        let decision = decide(Check::Passed, job, &recorded, &parts, now);
        assert_eq!(
            (decision.status, decision.actions),
            (status, actions),
            "{job:?} {recorded:?}"
        );
    }
}

#[test]
fn the_served_actions_are_exactly_the_actions_that_the_gates_accept() {
    let now = now();

    for (check, parts) in checks(now) {
        for job in JOBS {
            for recorded in recorded_pauses() {
                let decision = decide(check, job, &recorded, &parts, now);
                let scheduled = matches!(job, Job::Scheduled { .. });
                let resume = scheduled && resume_gate(&recorded);
                let sync_now =
                    crate::domain::sync_actions::sync_gate(job, &recorded, Some(&decision)).is_ok();
                let accepted: Vec<Action> = [
                    (sync_now, Action::SyncNow),
                    (scheduled && !resume, Action::Pause),
                    (resume, Action::Resume),
                ]
                .into_iter()
                .filter_map(|(accepts, action)| accepts.then_some(action))
                .collect();

                assert_eq!(
                    decision.actions, accepted,
                    "{check:?} {job:?} {recorded:?} {parts:?}"
                );
            }
        }
    }
}

fn condition(check: Check<'_>, job: Job, recorded: &[PauseCause]) -> Condition {
    decide(check, job, recorded, &[], now()).condition
}

#[test]
fn a_failed_part_is_named_apart_from_the_reason_and_the_old_status_still_joins_them() {
    let check = Check::Failed {
        part: Some("GitHub Directory"),
        reason: REFUSED,
    };

    let decision = decide(check, SCHEDULED, &[], &[], now());

    assert_eq!(
        decision.condition.connection,
        Connection::Failed {
            reason: REFUSED.to_owned(),
            part: Some("GitHub Directory".to_owned()),
        }
    );
    assert_eq!(
        decision.status,
        failing(&format!("GitHub Directory: {REFUSED}"))
    );
}

#[test]
fn a_recorded_pause_counts_beside_every_connection_state() {
    use PauseCause::{Admin, Upgrade};

    for (check, _) in checks(now()) {
        for (recorded, pause) in [
            (vec![], None),
            (vec![Admin], Some(Admin)),
            (vec![Admin, Upgrade], Some(Upgrade)),
        ] {
            assert_eq!(
                condition(check, SCHEDULED, &recorded).pause,
                pause,
                "{check:?} {recorded:?}"
            );
        }
    }
}

#[test]
fn a_job_suspended_without_a_record_is_a_pause_only_after_a_passed_check() {
    for (check, _) in checks(now()) {
        let passed = matches!(check, Check::Passed);

        assert_eq!(
            condition(check, Job::Scheduled { suspended: true }, &[]).pause,
            passed.then_some(PauseCause::Operator),
            "{check:?}"
        );
    }
}

#[test]
fn the_api_serialises_the_condition_as_a_connection_beside_a_pause() {
    let failed = |part| Check::Failed {
        part,
        reason: REFUSED,
    };
    for (check, recorded, expected) in [
        (
            Check::Passed,
            vec![],
            serde_json::json!({"connection": {"state": "confirmed"}, "pause": null}),
        ),
        (
            Check::Waiting { saved_at: now() },
            vec![PauseCause::Upgrade],
            serde_json::json!({"connection": {"state": "checking"}, "pause": "upgrade"}),
        ),
        (
            failed(None),
            vec![],
            serde_json::json!({
                "connection": {"state": "failed", "reason": REFUSED, "part": null},
                "pause": null,
            }),
        ),
        (
            failed(Some("GitHub Directory")),
            vec![PauseCause::Admin],
            serde_json::json!({
                "connection": {"state": "failed", "reason": REFUSED, "part": "GitHub Directory"},
                "pause": "admin",
            }),
        ),
    ] {
        assert_eq!(
            serde_json::to_value(condition(check, SCHEDULED, &recorded)).ok(),
            Some(expected),
            "{check:?} {recorded:?}"
        );
    }
}
