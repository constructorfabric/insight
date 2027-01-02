from __future__ import annotations

import json
import urllib.parse
import urllib.request
from collections.abc import Callable
from datetime import timedelta
from io import BytesIO
from uuid import UUID

import airbyte_requeue as requeue
import airbyte_requeue_fixture as fixtures
import airbyte_sync_poll as poll
import airbyte_sync_trigger as trigger
import pytest
from airbyte_estimate import Settings
from airbyte_launch import ANNOTATION, CAPACITY_WAIT, CapacityWait, Launch
from airbyte_requeue_fixture import BASE, FIRST_JOB, OTHER, Rig, pod
from pod_capacity import Pod
from test_airbyte_admission import PODS_PATH, SETTINGS, http_error

fixture = fixtures.fixture
rig = fixtures.rig


def stored_wait(rig: Rig) -> CapacityWait:
    return CapacityWait.model_validate_json(rig.api.workflow[CAPACITY_WAIT])


def recorded_withdrawal(rig: Rig) -> Launch:
    claim = rig.start_claim()
    now = rig.now()
    wait = requeue.withdrawal_wait(
        claim, None, requeue.Unscheduled("example-pod", now - timedelta(seconds=300)), (), None, 300, now
    )
    rig.api.workflow[CAPACITY_WAIT] = wait.mark_json()
    return claim


def wait_limit(monkeypatch: pytest.MonkeyPatch, seconds: int) -> None:
    settings = Settings.model_validate_json(SETTINGS).model_copy(update={"wait_limit_seconds": seconds})
    monkeypatch.setenv("AIRBYTE_CAPACITY_SETTINGS", settings.model_dump_json(by_alias=True))


def workflow_read_outage(
    rig: Rig, monkeypatch: pytest.MonkeyPatch, after_write: Callable[[CapacityWait], bool]
) -> None:
    started = None

    def urlopen(req: urllib.request.Request, **kwargs: object) -> BytesIO:
        nonlocal started
        if (
            req.full_url.endswith("/workflows/example")
            and req.data is None
            and CAPACITY_WAIT in rig.api.workflow
            and after_write(stored_wait(rig))
        ):
            if started is None:
                started = rig.seconds
            if rig.seconds - started < 35:
                raise http_error(503)
        return rig.urlopen(req, **kwargs)

    monkeypatch.setattr(urllib.request, "urlopen", urlopen)


@pytest.mark.parametrize("malformed", ["true", 1])
def test_malformed_confirmation_requires_airbyte_readback(rig: Rig, malformed: object) -> None:
    recorded_withdrawal(rig)
    wait = json.loads(rig.api.workflow[CAPACITY_WAIT])
    wait["withdrawal_confirmed"] = malformed
    rig.api.workflow[CAPACITY_WAIT] = json.dumps(wait)

    assert poll.main() == 0
    assert rig.api.events.index("cancel") < rig.api.events.index("sync")
    assert rig.evidence_jobs == [FIRST_JOB + 1]


@pytest.mark.parametrize("already_cancelled", [False, True])
def test_withdrawal_readback_recovers_within_the_poll_outage_window(
    rig: Rig, monkeypatch: pytest.MonkeyPatch, already_cancelled: bool
) -> None:
    rig.write_failure = "lost-committed"

    def after_write(wait: CapacityWait) -> bool:
        if wait.ended_at is not None:
            return False
        if already_cancelled:
            rig.states[FIRST_JOB] = "cancelled"
            rig.pods.clear()
        return True

    workflow_read_outage(rig, monkeypatch, after_write)

    assert poll.main() == 0
    assert rig.api.events.count("withdrawal-patch") == 1
    assert rig.api.events.count("cancel") == int(not already_cancelled)
    assert rig.evidence_jobs == [FIRST_JOB + 1]


def test_abandonment_readback_recovers_within_the_poll_outage_window(rig: Rig, monkeypatch: pytest.MonkeyPatch) -> None:
    rig.schedule_before_cancel = True
    rig.fail_after_unwithdrawn_poll = True
    monkeypatch.setenv("LAUNCH_UNREADABLE_SECONDS", "10")
    workflow_read_outage(rig, monkeypatch, lambda wait: wait.ended_at is not None)

    assert poll.main() == 1
    assert rig.evidence_jobs == [FIRST_JOB]
    assert stored_wait(rig).ended_at is not None
    assert "cancel" not in rig.api.events


@pytest.mark.parametrize("pod_gone", [False, True])
@pytest.mark.parametrize("terminal", ["cancelled", "succeeded", "failed"])
def test_restart_waits_for_the_recorded_job_after_pod_removal(
    rig: Rig, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str], pod_gone: bool, terminal: str
) -> None:
    claim = recorded_withdrawal(rig)
    rig.pods[FIRST_JOB] = [] if pod_gone else [pod(FIRST_JOB, deleting=True)]

    def settle(url: str, token: str, body: bytes | None = None, *, timeout: float = 30) -> bytes:
        result = rig.airbyte(url, token, body, timeout=timeout)
        if url.endswith("/api/v1/jobs/get"):
            rig.states[FIRST_JOB] = terminal
        return result

    monkeypatch.setattr(requeue, "request", settle)
    assert poll.main() == int(terminal == "failed")
    assert "cancel" not in rig.api.events
    assert "sleep" in rig.api.events
    completed = [
        json.loads(line)["fields"]["job_id"]
        for line in capsys.readouterr().err.splitlines()
        if '"event": "sync.completed"' in line
    ]
    if terminal == "cancelled":
        assert rig.evidence_jobs == completed == [FIRST_JOB + 1]
        assert stored_wait(rig).withdrawn_job == FIRST_JOB
    else:
        assert rig.evidence_jobs == completed == [FIRST_JOB]
        assert stored_wait(rig).attempt == claim.attempt
        assert stored_wait(rig).withdrawn_job is None


def test_missing_pod_can_be_replaced_by_a_running_replication(rig: Rig, monkeypatch: pytest.MonkeyPatch) -> None:
    recorded_withdrawal(rig)
    rig.pods[FIRST_JOB] = []
    read_replication = requeue.Admission.current_replication

    def replace_after_read(admission: requeue.Admission, connection: UUID, job: int) -> tuple[int, Pod] | None:
        result = read_replication(admission, connection, job)
        rig.pods[FIRST_JOB] = [pod(FIRST_JOB, scheduled=True, uid="example-new")]
        return result

    start = rig.seconds

    def finish_later(seconds: float) -> None:
        rig.sleep(seconds)
        if rig.seconds - start >= 180:
            rig.states[FIRST_JOB] = "succeeded"

    monkeypatch.setattr(requeue.Admission, "current_replication", replace_after_read)
    monkeypatch.setattr(requeue.time, "sleep", finish_later)

    assert poll.main() == 0
    assert rig.evidence_jobs == [FIRST_JOB]
    assert "cancel" not in rig.api.events


def test_unscheduled_replacement_recovers_after_receipt_write_outage(rig: Rig, monkeypatch: pytest.MonkeyPatch) -> None:
    rig.repeated_withdrawal = True
    failed_writes = 0

    def write(req: urllib.request.Request, **kwargs: object) -> BytesIO:
        nonlocal failed_writes
        if req.full_url.endswith("/workflows/example") and req.data is not None:
            annotation = json.loads(req.data)["metadata"]["annotations"].get(ANNOTATION)
            if annotation:
                receipt = Launch.model_validate_json(annotation)
                if receipt.job_id == FIRST_JOB + 1 and failed_writes < trigger.WRITE_ATTEMPTS:
                    failed_writes += 1
                    raise http_error(503)
        return rig.urlopen(req, **kwargs)

    def airbyte(url: str, token: str, body: bytes | None = None, *, timeout: float = 30) -> bytes:
        if url.endswith("/api/v1/connections/sync") and rig.history[0] == FIRST_JOB + 1:
            rig.repeated_withdrawal = False
        return rig.airbyte(url, token, body, timeout=timeout)

    def tick(seconds: float) -> None:
        rig.sleep(seconds)
        if rig.seconds > 1450 and rig.states.get(FIRST_JOB + 1) == "running":
            rig.states[FIRST_JOB + 1] = "failed"

    monkeypatch.setattr(urllib.request, "urlopen", write)
    monkeypatch.setattr(trigger, "request", airbyte)
    monkeypatch.setattr(trigger.time, "sleep", tick)

    assert poll.main() == 0
    assert failed_writes == trigger.WRITE_ATTEMPTS
    assert rig.api.events.count("cancel") == rig.api.events.count("sync") == 2
    assert rig.evidence_jobs == [FIRST_JOB + 2]


def test_abandoned_wait_keeps_the_live_claim_visible(rig: Rig) -> None:
    claim = recorded_withdrawal(rig)
    rig.pods[FIRST_JOB] = [pod(FIRST_JOB, scheduled=True)]

    assert trigger.workflow_launch(BASE) == claim
    wait = stored_wait(rig)
    assert wait.attempt == claim.attempt
    assert wait.withdrawn_job is None and wait.ended_at is not None


@pytest.mark.parametrize("command", ["check", "discover"])
def test_resend_uses_the_probe_when_only_a_short_command_leaves(
    rig: Rig, monkeypatch: pytest.MonkeyPatch, command: str
) -> None:
    rig.release_holder = False
    load = rig.active[0]
    short = pod(17, scheduled=True, connection=OTHER, uid="example-command")
    short = short.model_copy(
        update={
            "metadata": short.metadata.model_copy(
                update={"name": f"example-{command}", "labels": {**short.metadata.labels, "sync_step": command}}
            )
        }
    )
    rig.active.append(short)
    rig.active.append(pod(19, scheduled=True, uid="example-same-connection"))
    sent_at = []

    def advance(seconds: float) -> None:
        rig.sleep(seconds)
        if "cancel" in rig.api.events:
            rig.active = [load]

    original = rig.send

    def send() -> bytes:
        sent_at.append(rig.now())
        return original()

    monkeypatch.setattr(trigger.time, "sleep", advance)
    monkeypatch.setattr(rig, "send", send)

    assert poll.main() == 0
    assert sent_at == [rig.waits[0].next_probe_at]
    assert rig.waits[0].watched_pods == (load.metadata.uid,)


@pytest.mark.parametrize("code", [403, 503])
@pytest.mark.parametrize("listing", ["replication", "active"])
def test_pod_read_outage_does_not_stop_a_readable_airbyte_job(
    rig: Rig, monkeypatch: pytest.MonkeyPatch, code: int, listing: str
) -> None:
    end = rig.seconds + 120
    misses = []

    def urlopen(req: urllib.request.Request, **kwargs: object) -> BytesIO:
        url = urllib.parse.urlsplit(req.full_url)
        labels = urllib.parse.parse_qs(url.query).get("labelSelector", [""])[0]
        if url.path == PODS_PATH and (
            listing == "replication"
            and labels.startswith("job_id=")
            or listing == "active"
            and labels == "airbyte=job-pod"
        ):
            misses.append(rig.seconds)
            raise http_error(code)
        return rig.urlopen(req, **kwargs)

    def advance(seconds: float) -> None:
        rig.sleep(seconds)
        if rig.seconds >= end:
            rig.states[FIRST_JOB] = "succeeded"

    monkeypatch.setattr(urllib.request, "urlopen", urlopen)
    monkeypatch.setattr(trigger.time, "sleep", advance)

    assert poll.main() == 0
    assert len(misses) >= 3 and misses[-1] > end - 60
    assert rig.evidence_jobs == [FIRST_JOB]
    assert "withdrawal-patch" not in rig.api.events


@pytest.mark.parametrize("expiry", ["before_intent", "after_intent"])
def test_expired_capacity_episode_leaves_the_live_job_with_ordinary_polling(
    rig: Rig, monkeypatch: pytest.MonkeyPatch, expiry: str
) -> None:
    wait_limit(monkeypatch, 300 if expiry == "before_intent" else 310)
    write = rig.write_withdrawal

    def advance_on_write(req: urllib.request.Request, wait: CapacityWait) -> BytesIO:
        result = write(req, wait)
        rig.seconds += 15
        return result

    def settle(seconds: float) -> None:
        rig.sleep(seconds)
        rig.states[FIRST_JOB] = "succeeded"

    monkeypatch.setattr(rig, "write_withdrawal", advance_on_write)
    monkeypatch.setattr(trigger.time, "sleep", settle)

    assert poll.main() == 0
    assert rig.evidence_jobs == [FIRST_JOB]
    assert "cancel" not in rig.api.events and "sync" not in rig.api.events
    assert ("withdrawal-patch" in rig.api.events) is (expiry == "after_intent")
    if expiry == "after_intent":
        assert stored_wait(rig).ended_at is not None and stored_wait(rig).withdrawn_job is None


def test_successful_wait_updates_reset_the_conflict_budget(rig: Rig, monkeypatch: pytest.MonkeyPatch) -> None:
    rig.api.workflow.clear()
    rig.states.clear()
    conflicts = set()
    updates = []

    def urlopen(req: urllib.request.Request, **kwargs: object) -> BytesIO:
        if req.full_url.endswith("/workflows/example") and req.data is not None:
            annotations = json.loads(req.data)["metadata"]["annotations"]
            if CAPACITY_WAIT in annotations and ANNOTATION not in annotations:
                wait = CapacityWait.model_validate_json(annotations[CAPACITY_WAIT])
                if wait.reason not in conflicts:
                    conflicts.add(wait.reason)
                    raise http_error(409)
                updates.append(wait)
        return rig.urlopen(req, **kwargs)

    def advance(seconds: float) -> None:
        rig.sleep(seconds)
        if len(updates) == 6:
            rig.pods.clear()
            return
        current = rig.pods[FIRST_JOB][0]
        condition = current.status.conditions[0].model_copy(update={"message": f"Example delay {len(updates)}."})
        rig.pods[FIRST_JOB] = [
            current.model_copy(update={"status": current.status.model_copy(update={"conditions": (condition,)})})
        ]

    monkeypatch.setattr(urllib.request, "urlopen", urlopen)
    monkeypatch.setattr(trigger.time, "sleep", advance)
    assert trigger.workflow_launch(BASE).job_id == FIRST_JOB + 1
    assert len(conflicts) == len(updates) == 6
    assert {wait.started_at for wait in updates} == {updates[0].started_at}
