from __future__ import annotations

import json
from datetime import timedelta
from pathlib import Path

import airbyte_requeue as requeue
import airbyte_requeue_fixture as fixtures
import airbyte_sync_poll as poll
import airbyte_sync_trigger as trigger
import pytest
from airbyte_estimate import Settings
from airbyte_launch import ANNOTATION, CAPACITY_WAIT, CapacityWait, Launch
from airbyte_requeue_fixture import BASE, FIRST_JOB, OTHER, OTHER_NEW, REASON, STARTED, Rig, pod
from test_airbyte_admission import SETTINGS, UID, http_error

fixture = fixtures.fixture
rig = fixtures.rig


@pytest.mark.parametrize("lost", [False, True])
def test_unschedulable_job_withdraws_and_only_the_resend_completes(
    rig: Rig, lost: bool, capsys: pytest.CaptureFixture[str], tmp_path: Path
) -> None:
    rig.lose_cancel_reply = lost
    rig.fail_after_unwithdrawn_poll = True
    rig.pods[99] = [pod(99, deleting=True)]
    assert poll.main() == 0
    events = rig.api.events
    assert events.index("withdrawal-committed") < events.index("cancel") < events.index("sync")
    assert events.count("cancel") == events.count("sync") == 1
    assert rig.waits[0].reason == REASON[:500]
    assert json.loads(rig.waits[0].mark_json())["blocked_by_sync"] is True
    assert "holder" not in events
    assert rig.waits[0].attempt == 2
    assert rig.waits[0].workflow_started_at == STARTED
    assert rig.waits[0].withdrawn_job == FIRST_JOB
    assert not rig.waits[0].withdrawal_confirmed
    assert CapacityWait.model_validate_json(rig.api.workflow[CAPACITY_WAIT]).withdrawal_confirmed is True
    assert rig.evidence_jobs == [21]
    terminal = json.loads((tmp_path / "terminal.json").read_text())
    assert terminal["job_id"] == 21 and terminal["status"] == "succeeded"
    launch = Launch.model_validate_json((tmp_path / "launch.json").read_text())
    assert launch.job_id == 21
    completed = [line for line in capsys.readouterr().err.splitlines() if '"event": "sync.completed"' in line]
    assert len(completed) == 1 and '"job_id": 21' in completed[0]


@pytest.mark.parametrize("failure", ["conflict", "lost-uncommitted", "lost-committed"])
def test_cancellation_requires_the_identical_wait_on_readback(rig: Rig, failure: str) -> None:
    rig.write_failure = failure
    rig.fail_after_unwithdrawn_poll = True
    committed = failure == "lost-committed"
    assert poll.main() == (0 if committed else 1)
    assert ("cancel" in rig.api.events) is committed
    assert ("withdrawal-committed" in rig.api.events) is committed


@pytest.mark.parametrize("failure", ["conflict", "lost-uncommitted"])
def test_watch_abandons_a_write_without_an_identical_readback(rig: Rig, failure: str) -> None:
    rig.write_failure = failure
    watcher = requeue.Requeue(trigger.WorkflowLaunch())
    assert not watcher.watch(BASE, "example-token", rig.start_claim())
    assert rig.last_readback is None


@pytest.mark.parametrize("earlier", ["job_failed", "job_succeeded", "new_job", "pod_scheduled"])
def test_cancel_rechecks_the_job_the_connection_and_the_pod(
    rig: Rig, earlier: str, capsys: pytest.CaptureFixture[str], tmp_path: Path
) -> None:
    if earlier == "new_job":
        rig.latest_before_cancel = 21
    elif earlier == "pod_scheduled":
        rig.schedule_before_cancel = True
    else:
        rig.status_before_cancel = earlier.removeprefix("job_")
    rig.fail_after_unwithdrawn_poll = earlier not in {"job_succeeded", "job_failed"}

    assert poll.main() == (0 if earlier == "job_succeeded" else 1)
    assert "cancel" not in rig.api.events and "sync" not in rig.api.events
    wait = CapacityWait.model_validate_json(rig.api.workflow[CAPACITY_WAIT])
    assert wait.ended_at is not None and wait.withdrawn_job is None
    assert json.loads((tmp_path / "terminal.json").read_text())["job_id"] == FIRST_JOB
    if earlier == "new_job":
        assert '"current_job_id": 21' in capsys.readouterr().err


@pytest.mark.parametrize("status", ["running", "failed", "succeeded"])
def test_resend_requires_cancelled_status(
    rig: Rig, status: str, tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    rig.status_after_cancel = status
    rig.lose_cancel_reply = status == "failed"

    assert poll.main() == {"running": trigger.UNREADABLE, "failed": 1, "succeeded": 0}[status]
    assert rig.api.events.count("cancel") == 1
    assert "sync" not in rig.api.events
    if status == "running":
        assert not (tmp_path / "terminal.json").exists()
        assert rig.seconds == 1060
        assert not CapacityWait.model_validate_json(rig.api.workflow[CAPACITY_WAIT]).withdrawal_confirmed
    else:
        wait = CapacityWait.model_validate_json(rig.api.workflow[CAPACITY_WAIT])
        assert wait.ended_at is not None and wait.withdrawn_job is None
        assert rig.evidence_jobs == [FIRST_JOB]
    assert "Airbyte returned a different job state after cancellation." in capsys.readouterr().err


def test_cancel_conflict_preserves_the_original_success(rig: Rig, monkeypatch: pytest.MonkeyPatch) -> None:
    def completed(url: str, token: str, body: bytes | None = None, *, timeout: float = 30) -> bytes:
        if url.endswith("/api/v1/jobs/cancel"):
            rig.states[FIRST_JOB] = "succeeded"
            raise http_error(409)
        return rig.airbyte(url, token, body, timeout=timeout)

    monkeypatch.setattr(requeue, "request", completed)
    assert poll.main() == 0
    assert "sync" not in rig.api.events
    assert rig.evidence_jobs == [FIRST_JOB]


@pytest.mark.parametrize(("unreadable_seconds", "resends"), [(240, True), (200, False)])
def test_cancel_confirmation_uses_the_poll_outage_window(
    rig: Rig, unreadable_seconds: int, resends: bool, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("STATUS_UNREADABLE_THRESHOLD_SECONDS", str(unreadable_seconds))
    rig.status_after_cancel = "running"
    cancelled_at: float | None = None

    def confirm_later(seconds: float) -> None:
        nonlocal cancelled_at
        if "cancel" in rig.api.events and cancelled_at is None:
            cancelled_at = rig.seconds
        rig.sleep(seconds)
        if cancelled_at is not None and rig.seconds - cancelled_at >= 210:
            rig.states[FIRST_JOB] = "cancelled"

    def reject_expired_tokens(url: str, token: str, body: bytes | None = None, *, timeout: float = 30) -> bytes:
        if rig.seconds - float(token) >= 180:
            raise http_error(401)
        return rig.airbyte(url, token, body, timeout=timeout)

    def fresh_token() -> str:
        return str(rig.seconds)

    monkeypatch.setattr(poll, "oauth_token", fresh_token)
    monkeypatch.setattr(trigger, "oauth_token", fresh_token)
    monkeypatch.setattr(requeue, "request", reject_expired_tokens)
    monkeypatch.setattr(requeue.time, "sleep", confirm_later)
    assert poll.main() == (0 if resends else trigger.UNREADABLE)
    assert rig.api.events.count("cancel") == 1
    assert ("sync" in rig.api.events) is resends
    if not resends:
        assert cancelled_at is not None
        assert rig.seconds - cancelled_at == unreadable_seconds


@pytest.mark.parametrize("outage", ["pods", "job", "readback", "cancel"])
def test_transient_errors_stay_in_the_step(rig: Rig, outage: str) -> None:
    rig.fail_pod_reads = int(outage == "pods")
    rig.fail_job_reads = int(outage == "job")
    rig.fail_readback = outage == "readback"
    rig.lose_cancel_reply = outage == "cancel"
    assert poll.main() == 0
    assert rig.api.events.count("cancel") == rig.api.events.count("sync") == 1
    if outage == "readback":
        assert rig.poll_reads[FIRST_JOB] == 1


@pytest.mark.parametrize("current_job_changes", [False, True])
def test_cancel_retry_rechecks_current_job(rig: Rig, current_job_changes: bool) -> None:
    rig.reject_first_cancel = True
    rig.change_current_on_cancel_error = current_job_changes

    assert poll.main() == (trigger.UNREADABLE if current_job_changes else 0)
    assert rig.api.events.count("cancel-error") == 1
    assert ("cancel" in rig.api.events) is not current_job_changes
    assert ("sync" in rig.api.events) is not current_job_changes


@pytest.mark.parametrize("started", ["records", "later-attempt"])
def test_only_the_current_first_replication_before_progress_can_withdraw(rig: Rig, started: str) -> None:
    rig.fail_after_unwithdrawn_poll = True
    if started == "later-attempt":
        rig.pods[FIRST_JOB].append(pod(FIRST_JOB, attempt=1, scheduled=True))
    else:
        rig.already_started = True

    assert poll.main() == 1
    assert "withdrawal-patch" not in rig.api.events


@pytest.mark.parametrize("transition", ["recent", "missing"])
def test_threshold_uses_the_condition_or_first_observation(rig: Rig, transition: str) -> None:
    now = rig.now()
    condition_time = now - timedelta(seconds=270) if transition == "recent" else None
    rig.pods[FIRST_JOB] = [pod(FIRST_JOB, transitioned=condition_time)]
    assert poll.main() == 0
    assert rig.waits[0].started_at == now + timedelta(seconds=30 if transition == "recent" else 300)
    assert rig.waits[0].episode_started_at == (condition_time or now)


def test_resend_confirm_cannot_adopt_the_withdrawn_job_from_stale_history(rig: Rig) -> None:
    rig.lose_send_reply = True
    assert poll.main() == 0
    claim = Launch.model_validate_json(rig.api.workflow[ANNOTATION])
    assert (claim.previous_job, claim.job_id) == (FIRST_JOB, 21)


def test_recovery_checks_a_superseded_claim_and_waits_for_a_persisted_probe(rig: Rig) -> None:
    claim = rig.start_claim()
    now = rig.now()
    wait = requeue.withdrawal_wait(claim, None, requeue.Unscheduled("example-pod", now), (), None, 300, now)
    rig.api.workflow[CAPACITY_WAIT] = wait.mark_json()
    result = trigger.workflow_launch(BASE)
    assert result.job_id == 21
    assert rig.api.events.index("cancel") < rig.api.events.index("sleep") < rig.api.events.index("sync")
    assert rig.now() >= wait.next_probe_at


def test_episode_limit_survives_resend_and_includes_an_unplaced_pod(rig: Rig, monkeypatch: pytest.MonkeyPatch) -> None:
    rig.repeated_withdrawal = True
    settings = Settings.model_validate_json(SETTINGS).model_copy(update={"wait_limit_seconds": 660})
    monkeypatch.setenv("AIRBYTE_CAPACITY_SETTINGS", settings.model_dump_json(by_alias=True))

    assert poll.main() == trigger.CAPACITY_WAIT_EXCEEDED
    assert len(rig.waits) == 2
    first, second = rig.waits
    assert second.episode_started_at == first.episode_started_at
    assert second.probe_delay_seconds == 2 * first.probe_delay_seconds
    assert rig.api.events.count("sync") == 1 and rig.api.events.count("cancel") == 2


def test_probe_backoff_is_capped_and_departure_uses_uid(rig: Rig) -> None:
    now = rig.now()
    original = rig.active[0]
    observation = requeue.Unscheduled("example-pod", now)
    claim = rig.start_claim()
    first = requeue.withdrawal_wait(claim, None, observation, (original,), None, 1200, now)
    second = requeue.withdrawal_wait(claim, first, observation, (original,), None, 1200, now)
    assert second.next_probe_at == now + timedelta(minutes=30)
    assert not requeue.resend_ready(second, [original], now, 1200)
    replacement = original.model_copy(update={"metadata": original.metadata.model_copy(update={"uid": "new-uid"})})
    assert requeue.resend_ready(second, [replacement], now, 1200)
    assert requeue.resend_ready(second, [original], second.next_probe_at, 1200)
    next_wait = requeue.withdrawal_wait(claim, second, observation, (replacement,), None, 1200, now)
    assert not requeue.resend_ready(next_wait, [replacement], now, 1200)


@pytest.mark.parametrize("deleting", [False, True])
def test_queue_hold_ignores_only_its_withdrawn_and_deleting_pods(rig: Rig, deleting: bool) -> None:
    pending = pod(FIRST_JOB, deleting=deleting)
    if not deleting:
        assert pending.blocks_airbyte_queue("example-airbyte", rig.now(), 1800, FIRST_JOB - 1)
    assert not pending.blocks_airbyte_queue(
        "example-airbyte", rig.now(), 1800, FIRST_JOB - 1 if deleting else FIRST_JOB
    )


def test_legacy_waits_and_malformed_optional_members_keep_the_original_deadline(rig: Rig) -> None:
    wait = CapacityWait(workflow_uid=UID, workflow_started_at=STARTED, attempt=1, started_at=rig.now())
    raw = json.loads(wait.mark_json())
    assert CapacityWait.model_validate(raw) == wait
    raw.update(reason=[], withdrawn_job="bad", episode_started_at="bad", next_probe_at="bad", watched_pods=99)
    assert CapacityWait.model_validate(raw) == wait
    assert wait.deadline(60) == rig.now() + timedelta(seconds=60)


@pytest.mark.parametrize("has_other_sync", [True, False])
def test_prelaunch_wait_reports_another_sync_without_reading_its_connection(
    rig: Rig, has_other_sync: bool, monkeypatch: pytest.MonkeyPatch
) -> None:
    rig.api.workflow.clear()
    rig.states.clear()
    newest = pod(17, scheduled=True, connection=OTHER_NEW, uid="example-new", born=STARTED + timedelta(seconds=1))
    own = pod(16, scheduled=True, uid="example-own", born=STARTED - timedelta(seconds=1))
    oldest = pod(18, scheduled=True, connection=OTHER, deleting=True, uid="example-holder")
    sleeping = rig.sleep

    def release(seconds: float) -> None:
        sleeping(seconds)
        rig.pods.clear()

    rig.active = [newest, oldest, own] if has_other_sync else [own]
    monkeypatch.setattr(trigger.time, "sleep", release)
    assert trigger.workflow_launch(BASE).job_id == 21
    wait = CapacityWait.model_validate_json(rig.api.workflow[CAPACITY_WAIT])
    assert wait.reason == REASON[:500]
    assert json.loads(wait.mark_json()).get("blocked_by_sync", False) is has_other_sync
    assert "holder" not in rig.api.events
    assert rig.api.events.index("release") < rig.api.events.index("wait-start")
    assert rig.api.events.count("sleep") == 1


def test_wait_clears_the_blocker_without_resetting_its_start(rig: Rig, monkeypatch: pytest.MonkeyPatch) -> None:
    rig.api.workflow.clear()
    rig.states.clear()
    first_wait = []

    def release(seconds: float) -> None:
        rig.sleep(seconds)
        if not first_wait:
            first_wait.append(CapacityWait.model_validate_json(rig.api.workflow[CAPACITY_WAIT]))
            rig.active = []
        else:
            rig.pods.clear()

    monkeypatch.setattr(trigger.time, "sleep", release)
    assert trigger.workflow_launch(BASE).job_id == 21
    final = CapacityWait.model_validate_json(rig.api.workflow[CAPACITY_WAIT])
    assert json.loads(first_wait[0].mark_json())["blocked_by_sync"] is True
    assert "blocked_by_sync" not in json.loads(final.mark_json())
    assert final.started_at == first_wait[0].started_at
