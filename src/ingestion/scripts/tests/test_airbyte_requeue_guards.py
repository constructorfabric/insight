from __future__ import annotations

import urllib.parse
import urllib.request
from datetime import timedelta
from io import BytesIO

import airbyte_requeue as requeue
import airbyte_requeue_fixture as fixtures
import airbyte_sync_poll as poll
import airbyte_sync_trigger as trigger
import pytest
from airbyte_launch import ANNOTATION, CAPACITY_WAIT
from airbyte_requeue_fixture import BASE, FIRST_JOB, Rig, pod
from test_airbyte_admission import PODS_PATH
from test_airbyte_requeue_recovery import recorded_withdrawal, stored_wait, wait_limit

fixture = fixtures.fixture
rig = fixtures.rig


def test_watch_rechecks_the_pod_immediately_before_the_intent(rig: Rig, monkeypatch: pytest.MonkeyPatch) -> None:
    calls = 0

    def urlopen(req: urllib.request.Request, **kwargs: object) -> BytesIO:
        nonlocal calls
        if "labelSelector=job_id" in req.full_url:
            calls += 1
            if calls == 2:
                rig.pods[FIRST_JOB] = [pod(FIRST_JOB, scheduled=True)]
        return rig.urlopen(req, **kwargs)

    monkeypatch.setattr(urllib.request, "urlopen", urlopen)
    watcher = requeue.Requeue(trigger.WorkflowLaunch())
    assert not watcher.watch(BASE, "example-token", rig.start_claim())
    assert calls == 2 and CAPACITY_WAIT not in rig.api.workflow


def test_watch_does_not_write_for_a_claim_that_changed(rig: Rig) -> None:
    stale = rig.start_claim()
    current = stale.model_copy(update={"deadline": stale.deadline + 1})
    rig.api.workflow[ANNOTATION] = current.mark_json()

    watcher = requeue.Requeue(trigger.WorkflowLaunch())
    assert not watcher.watch(BASE, "example-token", stale)
    assert CAPACITY_WAIT not in rig.api.workflow


@pytest.mark.parametrize("changed", ["uid", "progress"])
def test_cancel_rejects_replaced_pods_and_replication_progress(rig: Rig, changed: str) -> None:
    claim = recorded_withdrawal(rig)
    if changed == "uid":
        rig.pods[FIRST_JOB] = [pod(FIRST_JOB, uid="example-replacement", transitioned=rig.now())]
    else:
        rig.already_started = True

    assert trigger.workflow_launch(BASE) == claim
    assert "cancel" not in rig.api.events and "sync" not in rig.api.events


def test_placed_pod_stops_kubernetes_reads_without_affecting_completion(
    rig: Rig, monkeypatch: pytest.MonkeyPatch
) -> None:
    rig.pods[FIRST_JOB] = [pod(FIRST_JOB, scheduled=True)]
    reads = []
    end = rig.seconds + 90

    def urlopen(req: urllib.request.Request, **kwargs: object) -> BytesIO:
        if urllib.parse.urlsplit(req.full_url).path == PODS_PATH:
            reads.append(rig.seconds)
        return rig.urlopen(req, **kwargs)

    def advance(seconds: float) -> None:
        rig.sleep(seconds)
        if rig.seconds >= end:
            rig.states[FIRST_JOB] = "succeeded"

    monkeypatch.setattr(urllib.request, "urlopen", urlopen)
    monkeypatch.setattr(trigger.time, "sleep", advance)
    assert poll.main() == 0
    assert reads == [end - 90]
    assert rig.evidence_jobs == [FIRST_JOB]


def test_watch_reuses_a_committed_intent_and_preserves_its_probe_delay(rig: Rig) -> None:
    claim = recorded_withdrawal(rig)
    saved = stored_wait(rig)
    watcher = requeue.Requeue(trigger.WorkflowLaunch())

    assert watcher.watch(BASE, "example-token", claim)
    assert stored_wait(rig) == saved
    assert "withdrawal-patch" not in rig.api.events


def test_resend_resets_observation_when_the_pod_name_is_reused(rig: Rig, monkeypatch: pytest.MonkeyPatch) -> None:
    rig.repeated_withdrawal = True
    wait_limit(monkeypatch, 660)
    sent_at = []

    def without_uid(job: int, *, age: int = 0) -> None:
        job_pod = pod(job, transitioned=rig.now() - timedelta(seconds=age) if age else None)
        rig.pods[job] = [
            job_pod.model_copy(
                update={
                    "metadata": job_pod.metadata.model_copy(
                        update={
                            "name": "example-replication",
                            "uid": None,
                            "labels": {**job_pod.metadata.labels, "sync_step": "replication"},
                        }
                    )
                }
            )
        ]

    original = rig.send

    def send() -> bytes:
        sent_at.append(rig.now())
        result = original()
        without_uid(FIRST_JOB + 1)
        return result

    without_uid(FIRST_JOB, age=300)
    monkeypatch.setattr(rig, "send", send)
    assert poll.main() == trigger.CAPACITY_WAIT_EXCEEDED
    assert len(rig.waits) == 2 and len(sent_at) == 1
    assert rig.waits[1].started_at == sent_at[0] + timedelta(seconds=300)
