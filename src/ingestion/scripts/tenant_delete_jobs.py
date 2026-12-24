"""The insight-v3-core BullMQ jobs of one tenant in Redis.

insight-v3-core keeps alert checks, alert notifications and the nightly scoring run in
BullMQ queues, and every scheduler and job id names the tenant. The ids come from
`src/backend/services/insight-v3-core/src/store/{alert_schedule,scoring_schedule}.rs`.
The BullMQ scripts remove each one, so no list or set of the queue keeps an id of the tenant.
"""

from __future__ import annotations

import asyncio
import os
import time
import uuid
from collections.abc import Awaitable, Callable, Sequence
from dataclasses import dataclass
from enum import StrEnum
from typing import Protocol

from bullmq import Queue
from redis.asyncio import Redis

#: Every state a BullMQ job can be in.
JOB_STATES = ("active", "completed", "delayed", "failed", "paused", "prioritized", "waiting", "waiting-children")
PAGE = 1000
#: `removeJob` returns 0 for a job that a worker holds, and -8 for the next job of a scheduler.
REMOVE_LOCKED = 0
REMOVE_SCHEDULED = -8
#: How long the delete waits for the jobs that workers hold, and how often it tries them again.
WAIT_SECS = 600.0
RETRY_SECS = 5.0
#: redis-py 8 waits 5 s for an answer by default. A Redis busy with its own disk writes can take longer.
REDIS_TIMEOUT_SECS = 30.0


class Store(StrEnum):
    ALERTS = "alerts"
    SCORING = "scoring"

    @property
    def env(self) -> str:
        return f"V3_{self.name}_REDIS_URL"

    @property
    def password_env(self) -> str:
        return f"V3_{self.name}_REDIS_PASSWORD"


@dataclass(frozen=True)
class V3Queue:
    name: str
    store: Store
    #: Ids of the schedulers of the tenant start with this. `{tenant}` is the UUID as 32 hex digits.
    scheduler_prefix: str | None
    #: Ids of the jobs of the tenant start with this, apart from the jobs a scheduler adds.
    job_prefix: str | None

    def owns_scheduler(self, scheduler_id: str, tenant: uuid.UUID) -> bool:
        return self.scheduler_prefix is not None and scheduler_id.startswith(_fill(self.scheduler_prefix, tenant))

    def owns_job(self, job_id: str, tenant: uuid.UUID) -> bool:
        # INVARIANT: BullMQ names the job a scheduler adds `repeat:<scheduler id>:<millis>`.
        if self.scheduler_prefix is not None and job_id.startswith("repeat:" + _fill(self.scheduler_prefix, tenant)):
            return True
        return self.job_prefix is not None and job_id.startswith(_fill(self.job_prefix, tenant))


QUEUES = (
    V3Queue("insight-v3-alerts-evaluate", Store.ALERTS, scheduler_prefix="rule:{tenant}:", job_prefix=None),
    V3Queue("insight-v3-alerts-deliver", Store.ALERTS, scheduler_prefix=None, job_prefix="{tenant}-"),
    V3Queue("insight-v3-scoring-nightly", Store.SCORING, scheduler_prefix="nightly:{tenant}", job_prefix=None),
)


def _fill(prefix: str, tenant: uuid.UUID) -> str:
    return prefix.format(tenant=tenant.hex)


@dataclass(frozen=True)
class Found:
    """The schedulers and jobs of the tenant in one queue."""

    queue: V3Queue
    schedulers: tuple[str, ...]
    jobs: tuple[str, ...]


@dataclass(frozen=True)
class Removed:
    found: Found
    #: Jobs that a worker holds. `removeJob` leaves them.
    running: tuple[str, ...] = ()
    #: Next jobs of a scheduler that still exists. `removeJob` leaves them.
    scheduled: tuple[str, ...] = ()


@dataclass(frozen=True)
class Clock:
    now: Callable[[], float] = time.monotonic
    sleep: Callable[[float], None] = time.sleep


def owned(queue: V3Queue, tenant: uuid.UUID, schedulers: Sequence[str], jobs: Sequence[str]) -> Found:
    return Found(
        queue,
        tuple(sorted(s for s in schedulers if queue.owns_scheduler(s, tenant))),
        tuple(sorted(j for j in jobs if queue.owns_job(j, tenant))),
    )


class Queues(Protocol):
    def ids(self, queue: V3Queue) -> tuple[list[str], list[str]]: ...
    def remove(self, found: Found) -> Removed: ...


@dataclass(frozen=True)
class Connection:
    url: str
    password: str | None


def connections() -> dict[Store, Connection]:
    """The Redis of each store that the chart names. A store with no Redis has no queue to clear."""
    found: dict[Store, Connection] = {}
    for store in Store:
        url = os.environ.get(store.env)
        if url:
            found[store] = Connection(url, os.environ.get(store.password_env) or None)
    return found


class BullQueues:
    """The queues of one Redis, through the BullMQ scripts."""

    def __init__(self, connection: Connection) -> None:
        self.connection = connection

    def ids(self, queue: V3Queue) -> tuple[list[str], list[str]]:
        return asyncio.run(self._with(queue, _ids))

    def remove(self, found: Found) -> Removed:
        return asyncio.run(self._with(found.queue, lambda bull: _remove(bull, found)))

    async def _with[T](self, queue: V3Queue, work: Callable[[Queue], Awaitable[T]]) -> T:
        client = Redis.from_url(
            self.connection.url,
            password=self.connection.password,
            decode_responses=True,
            socket_timeout=REDIS_TIMEOUT_SECS,
            socket_connect_timeout=REDIS_TIMEOUT_SECS,
        )
        bull = Queue(queue.name, {"connection": client})
        try:
            return await work(bull)
        finally:
            await bull.close()


async def _ids(bull: Queue) -> tuple[list[str], list[str]]:
    schedulers = [str(s["key"]) for s in await bull.getJobSchedulers(0, -1, True)]
    jobs: list[str] = []
    start = 0
    while page := await bull.getJobs(JOB_STATES, start, start + PAGE - 1, True):
        jobs += [str(job.id) for job in page]
        start += PAGE
    return schedulers, sorted(set(jobs))


async def _remove(bull: Queue, found: Found) -> Removed:
    for scheduler in found.schedulers:
        await bull.removeJobScheduler(scheduler)
    running: list[str] = []
    scheduled: list[str] = []
    for job in found.jobs:
        code = await bull.remove(job)
        if code == REMOVE_LOCKED:
            running.append(job)
        elif code == REMOVE_SCHEDULED:
            scheduled.append(job)
    return Removed(found, tuple(running), tuple(scheduled))


def plan(tenant: uuid.UUID, queues: dict[Store, Queues]) -> list[Found]:
    return [owned(queue, tenant, *queues[queue.store].ids(queue)) for queue in QUEUES if queue.store in queues]


def apply(
    tenant: uuid.UUID, queues: dict[Store, Queues], clock: Clock = Clock(), wait_secs: float = WAIT_SECS
) -> list[Found]:
    """Remove the schedulers first: each takes its next job with it, and a worker cannot add one again."""
    found = plan(tenant, queues)
    removed = [queues[f.queue.store].remove(f) for f in found]
    _refuse_scheduled(removed)
    _wait(queues, removed, clock, wait_secs)

    left = [
        f"{f.queue.name}: {', '.join([*f.schedulers, *f.jobs])}" for f in plan(tenant, queues) if f.schedulers or f.jobs
    ]
    if left:
        raise RuntimeError(f"BullMQ jobs of the tenant are still in Redis after the delete: {'; '.join(left)}")
    return found


def _wait(queues: dict[Store, Queues], removed: Sequence[Removed], clock: Clock, wait_secs: float) -> None:
    # SAFETY: a finished job stays in `completed` or `failed` with the id of the tenant.
    # Remove each held job again when its worker lets it go.
    deadline = clock.now() + wait_secs
    held = [r for r in removed if r.running]
    while held and clock.now() < deadline:
        clock.sleep(RETRY_SECS)
        held = [queues[r.found.queue.store].remove(Found(r.found.queue, (), r.running)) for r in held]
        _refuse_scheduled(held)
        held = [r for r in held if r.running]
    if held:
        jobs = ", ".join(job for r in held for job in r.running)
        raise RuntimeError(
            f"Workers still hold these jobs of the tenant after {wait_secs:.0f} s: {jobs}. "
            "Run the delete again when they end."
        )


def _refuse_scheduled(removed: Sequence[Removed]) -> None:
    jobs = [job for r in removed for job in r.scheduled]
    if jobs:
        raise RuntimeError(f"A scheduler of the tenant still exists, so BullMQ keeps its next jobs: {', '.join(jobs)}")


def report(found: Sequence[Found], skipped: Sequence[Store], *, applied: bool) -> str:
    verb = "removed" if applied else "to remove"
    out = [f"redis  {f.queue.name}  scheduler  {s}" for f in found for s in f.schedulers]
    out += [f"redis  {f.queue.name}  job  {j}" for f in found for j in f.jobs]
    schedulers = sum(len(f.schedulers) for f in found)
    jobs = sum(len(f.jobs) for f in found)
    out.append(f"redis: {len(found)} queues checked, {schedulers} schedulers and {jobs} jobs {verb}")
    out += [
        f"redis: {store.env} is not set. The delete does not check the {store} queues of insight-v3-core."
        for store in skipped
    ]
    return "\n".join(out)
