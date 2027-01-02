from __future__ import annotations

import io
import json
import sys
import urllib.parse
import urllib.request
from dataclasses import dataclass, field
from datetime import UTC, datetime, timedelta, tzinfo
from pathlib import Path
from uuid import UUID

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import airbyte_admission
import airbyte_requeue as requeue
import airbyte_sync_poll as poll
import airbyte_sync_trigger as trigger
import pod_capacity
import test_airbyte_admission as admission_tests
from airbyte_launch import ANNOTATION, CAPACITY_WAIT, CapacityWait, Launch
from pod_capacity import Condition, Pod, PodMetadata, PodSpec, PodStatus
from test_airbyte_admission import CONNECTION, PODS_PATH, UID, Fixture, http_error

fixture = admission_tests.fixture
STARTED = datetime(2026, 1, 1, tzinfo=UTC)
OTHER = UUID(int=99)
OTHER_NEW = UUID(int=98)
BASE = "https://example.com"
FIRST_JOB = 20
REASON = "Insufficient memory. " * 40


def pod(
    job: int,
    attempt: int = 0,
    *,
    connection: UUID = CONNECTION,
    uid: str = "example-pod",
    scheduled: bool = False,
    deleting: bool = False,
    transitioned: datetime | None = None,
    born: datetime = STARTED,
    phase: str | None = None,
) -> Pod:
    return Pod(
        metadata=PodMetadata(
            name=f"replication-job-{job}-attempt-{attempt}",
            namespace="example-airbyte",
            labels={
                "airbyte": "job-pod",
                "job_id": str(job),
                "connection_id": str(connection),
                "attempt_id": str(attempt),
            },
            uid=uid,
            creationTimestamp=born,
            deletionTimestamp=born if deleting else None,
        ),
        spec=PodSpec(nodeName="example" if scheduled else None, containers=()),
        status=PodStatus(
            phase=phase or ("Running" if scheduled else "Pending"),
            conditions=(
                Condition(
                    type="PodScheduled",
                    status=str(scheduled),
                    reason=None if scheduled else "Unschedulable",
                    message=None if scheduled else REASON,
                    lastTransitionTime=transitioned,
                ),
            ),
        ),
    )


@dataclass
class Rig:
    api: Fixture
    seconds: float = 1000
    pods: dict[int, list[Pod]] = field(default_factory=dict)
    active: list[Pod] = field(default_factory=list)
    states: dict[int, str] = field(default_factory=lambda: {FIRST_JOB: "running"})
    history: tuple[int, ...] = (FIRST_JOB, 19)
    waits: list[CapacityWait] = field(default_factory=list)
    write_failure: str | None = None
    latest_before_cancel: int | None = None
    status_before_cancel: str | None = None
    schedule_before_cancel: bool = False
    status_after_cancel: str = "cancelled"
    reject_first_cancel: bool = False
    change_current_on_cancel_error: bool = False
    lose_cancel_reply: bool = False
    lose_send_reply: bool = False
    release_holder: bool = True
    fail_job_reads: int = 0
    fail_pod_reads: int = 0
    fail_readback: bool = False
    fail_after_unwithdrawn_poll: bool = False
    repeated_withdrawal: bool = False
    already_started: bool = False
    poll_reads: dict[int, int] = field(default_factory=dict)
    evidence_jobs: list[int] = field(default_factory=list)
    last_readback: CapacityWait | None = None

    def now(self) -> datetime:
        return STARTED + timedelta(seconds=self.seconds)

    def start_claim(self) -> Launch:
        claim = Launch(
            workflow_uid=UID,
            workflow_started_at=STARTED,
            connection=CONNECTION,
            previous_job=19,
            deadline=self.now().timestamp() + 600,
            read_deadline=self.now().timestamp() + 1800,
            outcome="accepted",
            job_id=FIRST_JOB,
        )
        self.api.workflow[ANNOTATION] = claim.mark_json()
        return claim

    def sleep(self, seconds: float) -> None:
        assert "sync" in self.api.events or not self.api.lease.get("holderIdentity")
        self.seconds += seconds
        assert self.seconds < 4000, "the withdrawal must finish within its time limit"
        self.api.events.append("sleep")
        if self.release_holder and "cancel" in self.api.events:
            self.active.clear()

    def urlopen(self, req: urllib.request.Request, **kwargs: object) -> io.BytesIO:
        url = urllib.parse.urlsplit(req.full_url)
        if url.hostname == "example.com":
            body = json.loads(req.data or b"{}")
            job = body["id"]
            self.poll_reads[job] = self.poll_reads.get(job, 0) + 1
            if self.fail_after_unwithdrawn_poll and self.poll_reads[job] > 1 and "cancel" not in self.api.events:
                self.states[job] = "failed"
            return io.BytesIO(self.job(job))
        if url.path == PODS_PATH:
            return self.pod_list(urllib.parse.parse_qs(url.query))
        if not url.path.endswith("/workflows/example"):
            return self.api.urlopen(req, **kwargs)
        if req.data is None:
            wait = self.api.workflow.get(CAPACITY_WAIT)
            if wait is not None:
                if self.fail_readback:
                    self.fail_readback = False
                    raise http_error(503)
                self.last_readback = CapacityWait.model_validate_json(wait)
            return self.api.urlopen(req, **kwargs)
        patch = json.loads(req.data)["metadata"]["annotations"]
        if CAPACITY_WAIT in patch:
            wait = CapacityWait.model_validate_json(patch[CAPACITY_WAIT])
            if (
                wait.withdrawn_job is not None
                and not wait.withdrawal_confirmed
                and wait.ended_at is None
                and wait.attempt not in {prior.attempt for prior in self.waits}
            ):
                return self.write_withdrawal(req, wait)
        return self.api.urlopen(req, **kwargs)

    def write_withdrawal(self, req: urllib.request.Request, wait: CapacityWait) -> io.BytesIO:
        self.api.events.append("withdrawal-patch")
        if self.write_failure == "conflict":
            raise http_error(409)
        if self.write_failure == "lost-uncommitted":
            raise TimeoutError
        response = self.api.urlopen(req)
        self.waits.append(wait)
        self.api.events.append("withdrawal-committed")
        if self.write_failure == "lost-committed":
            raise TimeoutError
        return response

    def pod_list(self, query: dict[str, list[str]]) -> io.BytesIO:
        labels = query.get("labelSelector", [""])[0]
        if labels.startswith("job_id="):
            if self.fail_pod_reads > 0 and not self.api.lease.get("holderIdentity"):
                self.fail_pod_reads -= 1
                raise http_error(503)
            job = int(labels.split(",")[0].removeprefix("job_id="))
            items = self.pods.get(job, [])
            if self.schedule_before_cancel and self.waits and job == FIRST_JOB:
                items = [pod(job, scheduled=True)]
        elif labels == "airbyte=job-pod":
            items = self.active
        else:
            assert self.api.lease.get("holderIdentity")
            items = self.active + [item for pods in self.pods.values() for item in pods]
        return io.BytesIO(
            json.dumps({"items": [item.model_dump(mode="json", by_alias=True) for item in items]}).encode()
        )

    def job(self, job: int) -> bytes:
        status = self.states[job]
        attempts = []
        if status == "succeeded" or self.already_started:
            attempts = [{"attempt": {"id": 0, "streamStats": [{"streamName": "example"}]}}]
        elif status in {"running", "failed"}:
            attempts = [{"attempt": {"id": 0, "totalStats": {"recordsEmitted": 0}}}]
        return (
            requeue.JobState.model_validate(
                {
                    "job": {"id": job, "configId": str(CONNECTION), "configType": "sync", "status": status},
                    "attempts": attempts,
                }
            )
            .model_dump_json(by_alias=True)
            .encode()
        )

    def airbyte(self, url: str, token: str, body: bytes | None = None, *, timeout: float = 30) -> bytes:
        path = urllib.parse.urlsplit(url).path
        if path == "/api/v1/jobs/get":
            job = json.loads(body or b"{}")["id"]
            if self.status_before_cancel is not None and self.waits and "cancel" not in self.api.events:
                self.states[job] = self.status_before_cancel
            if self.fail_job_reads > 0 and self.waits:
                self.fail_job_reads -= 1
                raise http_error(503)
            return self.job(job)
        if path == "/api/v1/jobs/cancel":
            return self.cancel(json.loads(body or b"{}")["id"])
        if path == "/api/public/v1/jobs":
            history = self.history
            if self.latest_before_cancel is not None and self.waits and "cancel" not in self.api.events:
                history = (self.latest_before_cancel, FIRST_JOB)
            elif self.lose_send_reply and "sync" not in self.api.events and "cancel" in self.api.events:
                history = (19,)
            elif self.lose_send_reply and "sync" in self.api.events:
                history = (FIRST_JOB,)
                self.lose_send_reply = False
            return json.dumps(
                {"data": [{"jobId": job, "connectionId": str(CONNECTION), "jobType": "sync"} for job in history]}
            ).encode()
        if path == "/api/v1/connections/sync":
            return self.send()
        if path == "/api/v1/connections/get" and json.loads(body or b"{}").get("connectionId") in {
            str(OTHER),
            str(OTHER_NEW),
        }:
            self.api.events.append("holder")
            raise AssertionError("A capacity wait must not read another sync's connection name")
        return self.api.airbyte(url, token, body)

    def cancel(self, job: int) -> bytes:
        wait = self.last_readback
        assert wait is not None and wait.withdrawn_job == job
        assert wait == CapacityWait.model_validate_json(self.api.workflow[CAPACITY_WAIT])
        assert self.states[job] == "running"
        assert not self.api.lease.get("holderIdentity")
        if self.reject_first_cancel:
            self.reject_first_cancel = False
            self.api.events.append("cancel-error")
            if self.change_current_on_cancel_error:
                self.latest_before_cancel = job + 1
            raise http_error(503)
        self.api.events.append("cancel")
        self.states[job] = self.status_after_cancel
        if self.lose_cancel_reply:
            raise TimeoutError
        return b"{}"

    def send(self) -> bytes:
        prior = self.history[0]
        assert self.states.get(prior) in {None, "cancelled", "succeeded", "failed"}
        assert self.api.lease.get("holderIdentity")
        self.api.events.append("sync")
        job = prior + 1
        self.api.job_id = job
        self.history = (job, prior)
        if self.repeated_withdrawal:
            self.states[job] = "running"
            self.pods = {job: [pod(job, transitioned=self.now(), born=self.now())]}
        else:
            self.states[job] = "succeeded"
            self.pods[job] = [pod(job, scheduled=True)]
        if self.lose_send_reply:
            raise TimeoutError
        return json.dumps({"job": {"id": job}}).encode()


@pytest.fixture
def rig(fixture: Fixture, monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> Rig:
    rig = Rig(fixture)
    terminal_path = tmp_path / "terminal.json"
    write_text = Path.write_text

    def track_evidence(path: Path, data: str, *args: object, **kwargs: object) -> int:
        if path == terminal_path:
            rig.evidence_jobs.append(json.loads(data)["job_id"])
        return write_text(path, data, *args, **kwargs)

    class Clock(datetime):
        @classmethod
        def now(cls, tz: tzinfo | None = None) -> datetime:
            return rig.now().astimezone(tz)

    for module in (requeue, trigger, airbyte_admission, pod_capacity):
        monkeypatch.setattr(module, "datetime", Clock)
    monkeypatch.setattr(trigger.time, "monotonic", lambda: rig.seconds)
    monkeypatch.setattr(trigger.time, "time", lambda: rig.now().timestamp())
    monkeypatch.setattr(trigger.time, "sleep", rig.sleep)
    monkeypatch.setattr(urllib.request, "urlopen", rig.urlopen)
    monkeypatch.setattr(trigger, "request", rig.airbyte)
    monkeypatch.setattr(requeue, "request", rig.airbyte)
    monkeypatch.setattr(poll, "WorkflowLaunch", trigger.WorkflowLaunch)
    monkeypatch.setattr(poll, "oauth_token", lambda: "example-token")
    monkeypatch.setattr(Path, "write_text", track_evidence)
    for key, value in {
        "WORKFLOW_UID": str(UID),
        "JOB_ID": str(FIRST_JOB),
        "POLL_INTERVAL_SECONDS": "30",
        "STATUS_UNREADABLE_THRESHOLD_SECONDS": "60",
        "LAUNCH_UNREADABLE_SECONDS": "60",
        "AIRBYTE_EVIDENCE_PATH": str(terminal_path),
        "AIRBYTE_LAUNCH_EVIDENCE_PATH": str(tmp_path / "launch.json"),
    }.items():
        monkeypatch.setenv(key, value)
    rig.start_claim()
    rig.pods[FIRST_JOB] = [pod(FIRST_JOB, transitioned=rig.now() - timedelta(seconds=300))]
    rig.active = [pod(18, connection=OTHER, scheduled=True, uid="example-holder")]
    return rig
