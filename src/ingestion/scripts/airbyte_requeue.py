from __future__ import annotations

import json
import time
import urllib.error
from collections.abc import Callable, Iterable, Iterator
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta
from enum import Enum, auto
from typing import Literal
from uuid import UUID

import insight_logging
from airbyte_admission import CHECK_INTERVAL_SECONDS, Admission, CapacityUnreadable, read_wait, replication_attempt
from airbyte_auth import request
from airbyte_launch import (
    CAPACITY_WAIT,
    CLAIM_WRITE_TIMEOUT_SECONDS,
    CapacityWait,
    Launch,
    WorkflowLaunch,
    WorkflowMetadata,
    read_claim,
)
from airbyte_resources import Response
from api_response import UnreadableResponse, parse_response, transient_error
from capacity_lease import CapacityConfigurationError
from pod_capacity import Condition, Pod
from pydantic import Field, JsonValue, NonNegativeInt

MAX_PROBE_DELAY_SECONDS = 1800
MAX_REASON_CHARS = 500
TERMINAL_JOBS = {"succeeded", "failed", "cancelled"}

JobHistory = Callable[[str, UUID, str], tuple[int, ...]]


class Job(Response):
    id: int
    connection: UUID = Field(alias="configId")
    kind: Literal["sync"] = Field(alias="configType")
    status: Literal["pending", "queued", "running", "incomplete", "succeeded", "failed", "cancelled"]


class AttemptStats(Response):
    records_emitted: NonNegativeInt | None = Field(default=None, alias="recordsEmitted")
    records_committed: NonNegativeInt | None = Field(default=None, alias="recordsCommitted")
    bytes_emitted: NonNegativeInt | None = Field(default=None, alias="bytesEmitted")
    state_messages: NonNegativeInt | None = Field(default=None, alias="stateMessagesEmitted")


class Attempt(Response):
    id: NonNegativeInt
    records: NonNegativeInt | None = Field(default=None, alias="recordsSynced")
    bytes_synced: NonNegativeInt | None = Field(default=None, alias="bytesSynced")
    started_at: NonNegativeInt | None = Field(default=None, alias="startedAt")
    streams: tuple[JsonValue, ...] | None = Field(default=None, alias="streamStats")
    stats: AttemptStats | None = Field(default=None, alias="totalStats")

    def started(self) -> bool:
        return bool(
            self.started_at
            or self.records
            or self.bytes_synced
            or self.streams
            or (self.stats and any(self.stats.model_dump().values()))
        )


class AttemptInfo(Response):
    attempt: Attempt


class JobState(Response):
    job: Job
    attempts: tuple[AttemptInfo, ...] = ()

    def first_replication_has_not_started(self) -> bool:
        return len(self.attempts) == 1 and self.attempts[0].attempt.id == 0 and not self.attempts[0].attempt.started()


def scheduling_reason(message: str | None) -> str | None:
    return message[:MAX_REASON_CHARS] if message else None


def replication_connections(pods: Iterable[Pod]) -> Iterator[tuple[Pod, UUID]]:
    for pod in pods:
        labels = pod.metadata.labels
        job = labels.get("job_id", "")
        if not job or replication_attempt(pod, job) is None:
            continue
        try:
            connection = UUID(labels.get("connection_id", ""))
        except ValueError:
            continue
        yield pod, connection


def has_other_sync(pods: Iterable[Pod], connection: UUID) -> bool:
    return any(other != connection for _, other in replication_connections(pods))


def resend_ready(wait: CapacityWait, active_jobs: Iterable[Pod], now: datetime, threshold: int) -> bool:
    active_uids = {pod.metadata.uid for pod in active_jobs}
    next_probe_at = wait.next_probe_at or wait.started_at + timedelta(seconds=threshold)
    return now >= next_probe_at or any(uid not in active_uids for uid in (wait.watched_pods or ()))


def superseded_wait(metadata: WorkflowMetadata, claim: Launch | None) -> CapacityWait | None:
    if claim is None or claim.job_id is None or claim.workflow_started_at != metadata.started_at:
        return None
    wait = read_wait(metadata)
    if (
        wait is not None
        and wait.workflow_started_at == metadata.started_at
        and wait.attempt > claim.attempt
        and wait.ended_at is None
        and wait.withdrawn_job == claim.job_id
    ):
        return wait
    return None


def commit_wait(store: WorkflowLaunch, metadata: WorkflowMetadata, wait: CapacityWait) -> bool:
    try:
        store.write_annotations(metadata, {CAPACITY_WAIT: wait.mark_json()}, timeout=CLAIM_WRITE_TIMEOUT_SECONDS)
    except OSError as error:
        if not (transient_error(error) or isinstance(error, urllib.error.HTTPError) and error.code == 409):
            raise
    try:
        current = store.read()
    except OSError as error:
        if not transient_error(error):
            raise
        current = store.read_until(time.monotonic() + CLAIM_WRITE_TIMEOUT_SECONDS)
    return matches_wait(current, wait)


def matches_wait(metadata: WorkflowMetadata, wait: CapacityWait) -> bool:
    return metadata.started_at == wait.workflow_started_at and read_wait(metadata) == wait


def abandon_withdrawal(store: WorkflowLaunch, metadata: WorkflowMetadata, wait: CapacityWait, attempt: int) -> bool:
    abandoned = wait.model_copy(
        update={
            "attempt": attempt,
            "ended_at": max(wait.started_at, datetime.now(UTC)),
            "withdrawn_job": None,
            "withdrawal_confirmed": None,
            "withdrawn_pod": None,
            "watched_pods": None,
            "next_probe_at": None,
        }
    )
    return commit_wait(store, metadata, abandoned)


def read_job(url: str, token: str, claim: Launch) -> JobState:
    body = json.dumps({"id": claim.job_id}).encode()
    state = parse_response(JobState, request(f"{url}/api/v1/jobs/get", token, body))
    if state.job.id != claim.job_id or state.job.connection != claim.connection:
        raise UnreadableResponse("The Airbyte job response identifies a different sync.")
    return state


def unscheduled_replication(current: tuple[int, Pod] | None) -> tuple[str, Condition] | None:
    if current is None or current[0] != 0:
        return None
    pod = current[1]
    condition = pod.unschedulable()
    if condition is None:
        return None
    return pod.metadata.uid or pod.metadata.name, condition


@dataclass(frozen=True)
class Unscheduled:
    pod: str
    since: datetime

    @classmethod
    def observe(cls, pod: str, condition: Condition, previous: Unscheduled | None, now: datetime) -> Unscheduled:
        since = previous.since if previous is not None and previous.pod == pod else now
        return cls(pod, condition.transitioned_at or since)


class Requeue:
    def __init__(self, store: WorkflowLaunch) -> None:
        self.store = store
        self.admission = Admission(store)
        self.reset()

    def reset(self) -> None:
        self.observation: Unscheduled | None = None
        self.replication_started = False
        self.wait_to_confirm: CapacityWait | None = None

    def watch(self, url: str, token: str, claim: Launch) -> bool:
        if self.wait_to_confirm is not None:
            committed = matches_wait(self.store.read(), self.wait_to_confirm)
            self.wait_to_confirm = None
            return committed

        observation = self.observe(claim)
        if observation is None:
            return False
        seen, _ = observation
        threshold = self.admission.settings.unschedulable_seconds
        if (datetime.now(UTC) - seen.since).total_seconds() < threshold:
            return False

        state = read_job(url, token, claim)
        if state.job.status in TERMINAL_JOBS or not state.first_replication_has_not_started():
            return False

        try:
            active = self.admission.active_jobs()
        except (OSError, ValueError, CapacityConfigurationError):
            return False

        metadata = self.store.read()
        if superseded_wait(metadata, claim) is not None:
            return True
        if metadata.started_at != claim.workflow_started_at:
            return False
        persisted = read_claim(metadata, claim.connection)
        if persisted != claim:
            pending = claim.model_copy(update={"outcome": "pending", "job_id": None, "pod_request": None})
            if persisted == pending:
                try:
                    self.store.write(metadata, claim, timeout=CLAIM_WRITE_TIMEOUT_SECONDS)
                except urllib.error.HTTPError as error:
                    if error.code != 409:
                        raise
            return False

        observation = self.observe(claim)
        if observation is None:
            return False
        seen, condition = observation
        now = datetime.now(UTC)
        if (now - seen.since).total_seconds() < threshold:
            return False
        wait = withdrawal_wait(
            claim, read_wait(metadata), seen, active, scheduling_reason(condition.message), threshold, now
        )
        if wait_expired(wait, self.admission.settings.wait_limit_seconds, now):
            return False

        self.wait_to_confirm = wait
        committed = commit_wait(self.store, metadata, wait)
        self.wait_to_confirm = None
        return committed

    def observe(self, claim: Launch) -> tuple[Unscheduled, Condition] | None:
        if self.replication_started or claim.job_id is None:
            return None
        try:
            current = self.admission.current_replication(claim.connection, claim.job_id)
        except (OSError, ValueError, CapacityConfigurationError):
            self.observation = None
            return None
        if current is not None and (current[0] != 0 or current[1].spec.node):
            self.replication_started = True
        reading = unscheduled_replication(current)
        if reading is None:
            self.observation = None
            return None

        pod, condition = reading
        self.observation = Unscheduled.observe(pod, condition, self.observation, datetime.now(UTC))
        return self.observation, condition


def withdrawal_wait(
    claim: Launch,
    previous: CapacityWait | None,
    observation: Unscheduled,
    active_jobs: tuple[Pod, ...],
    reason: str | None,
    threshold: int,
    now: datetime,
) -> CapacityWait:
    origin = max(claim.workflow_started_at, min(observation.since, now))
    delay = threshold
    if previous is not None and previous.workflow_started_at == claim.workflow_started_at:
        origin = previous.episode_origin()
        if previous.probe_delay_seconds is not None:
            delay = 2 * previous.probe_delay_seconds
    delay = min(delay, MAX_PROBE_DELAY_SECONDS)
    return CapacityWait(
        workflow_uid=claim.workflow_uid,
        workflow_started_at=claim.workflow_started_at,
        attempt=claim.attempt + 1,
        started_at=max(claim.workflow_started_at, now),
        withdrawn_job=claim.job_id,
        withdrawn_pod=observation.pod,
        episode_started_at=origin,
        watched_pods=tuple(
            pod.metadata.uid
            for pod, connection in replication_connections(active_jobs)
            if pod.metadata.uid is not None and connection != claim.connection
        ),
        probe_delay_seconds=delay,
        next_probe_at=now + timedelta(seconds=delay),
        reason=reason,
        blocked_by_sync=has_other_sync(active_jobs, claim.connection),
    )


def wait_expired(wait: CapacityWait, limit_seconds: int, now: datetime) -> bool:
    deadline = wait.deadline(limit_seconds)
    return deadline is not None and now >= deadline


class CancelGuard(Enum):
    READY = auto()
    ABANDON = auto()
    POD_UNAVAILABLE = auto()


def finish_withdrawal(
    admission: Admission,
    url: str,
    oauth_token: Callable[[], str],
    claim: Launch,
    wait: CapacityWait,
    jobs: JobHistory,
    retry_seconds: int,
) -> bool:
    log = insight_logging.configure("airbyte-sync")
    deadline = time.monotonic() + retry_seconds
    cancel_sent = False
    await_terminal = False
    cancel_error: urllib.error.HTTPError | None = None
    while True:
        try:
            token = oauth_token()
            state = read_job(url, token, claim)
            status = state.job.status
            if status == "cancelled":
                return True
            if cancel_sent:
                log.error(
                    "Airbyte returned a different job state after cancellation.",
                    extra={"job_id": claim.job_id, "status": status},
                )
            if status in TERMINAL_JOBS:
                return False
            if cancel_error is not None:
                raise cancel_error
            if not await_terminal:
                guard = cancel_guard(admission, url, token, claim, wait, jobs, state)
                expired = wait_expired(wait, admission.settings.wait_limit_seconds, datetime.now(UTC))
                if not cancel_sent and (guard is CancelGuard.ABANDON or expired):
                    return False
                elif guard is CancelGuard.READY and not expired and time.monotonic() < deadline:
                    cancel_sent = True
                    body = json.dumps({"id": claim.job_id}).encode()
                    try:
                        request(f"{url}/api/v1/jobs/cancel", token, body)
                    except urllib.error.HTTPError as error:
                        if transient_error(error):
                            raise
                        cancel_error = error
                    await_terminal = True
                    continue
        except OSError as error:
            if not transient_error(error):
                raise
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            break
        time.sleep(min(CHECK_INTERVAL_SECONDS, remaining))
        if time.monotonic() >= deadline:
            break
    raise CapacityUnreadable(
        "Confirm the Airbyte job withdrawal",
        TimeoutError("Airbyte did not confirm the withdrawal within the time limit."),
    )


def cancel_guard(
    admission: Admission, url: str, token: str, claim: Launch, wait: CapacityWait, jobs: JobHistory, state: JobState
) -> CancelGuard:
    if claim.job_id is None:
        return CancelGuard.ABANDON
    replication = admission.current_replication(claim.connection, claim.job_id)
    if replication is None or replication[1].metadata.deleted_at is not None:
        return CancelGuard.POD_UNAVAILABLE

    history = jobs(url, claim.connection, token)
    current = history[0] if history else None
    if current != claim.job_id:
        insight_logging.configure("airbyte-sync").error(
            "The Airbyte connection has a different current job.",
            extra={"job_id": claim.job_id, "current_job_id": current},
        )
        return CancelGuard.ABANDON

    pod = unscheduled_replication(replication)
    if (
        pod is not None
        and (wait.withdrawn_pod is None or pod[0] == wait.withdrawn_pod)
        and state.first_replication_has_not_started()
    ):
        return CancelGuard.READY
    return CancelGuard.ABANDON
