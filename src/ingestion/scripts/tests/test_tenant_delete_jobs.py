"""The tenant delete removes the insight-v3-core BullMQ jobs of one tenant and keeps the jobs of every other tenant (#4697)."""

from __future__ import annotations

import uuid
from dataclasses import dataclass, field

import pytest
import tenant_delete_jobs as jobs

TENANT_A = uuid.UUID("aaaaaaaa-0000-4000-8000-00000000000a")
TENANT_B = uuid.UUID("bbbbbbbb-0000-4000-8000-00000000000b")
#: Rule and notification ids repeat across tenants.
RULE = uuid.UUID("11111111-0000-4000-8000-000000000001")
NOTIFICATION = uuid.UUID("22222222-0000-4000-8000-000000000002")
EVALUATE, DELIVER, NIGHTLY = jobs.QUEUES


def _state(tenant: uuid.UUID) -> dict[str, tuple[set[str], set[str]]]:
    """Scheduler and job ids of one tenant, as insight-v3-core and BullMQ write them."""
    t, rule, notification = tenant.hex, RULE.hex, NOTIFICATION.hex
    return {
        EVALUATE.name: ({f"rule:{t}:{rule}"}, {f"repeat:rule:{t}:{rule}:1798020161076"}),
        DELIVER.name: (set(), {f"{t}-{notification}", f"{t}-{rule}"}),
        NIGHTLY.name: ({f"nightly:{t}"}, {f"repeat:nightly:{t}:1798081200000"}),
    }


#: Ids of an older release name no tenant. The delete cannot tell whose they are and keeps them.
UNTENANTED = {
    EVALUATE.name: ({f"rule:{RULE.hex}"}, {f"repeat:rule:{RULE.hex}:1798020161076"}),
    DELIVER.name: (set(), set()),
    NIGHTLY.name: ({"nightly"}, {"repeat:nightly:1798081200000"}),
}


def _union(*states: dict[str, tuple[set[str], set[str]]]) -> dict[str, tuple[set[str], set[str]]]:
    return {
        name: (set().union(*(s[name][0] for s in states)), set().union(*(s[name][1] for s in states)))
        for name in states[0]
    }


@dataclass
class FakeQueues:
    """One Redis. A removed scheduler takes its next job with it, as `removeJobScheduler` does."""

    held: dict[str, tuple[set[str], set[str]]]
    #: Jobs that a worker holds: `removeJob` returns 0 and leaves them.
    running: set[str] = field(default_factory=set)
    #: Next jobs of a scheduler that still exists: `removeJob` returns -8 and leaves them.
    scheduled: set[str] = field(default_factory=set)
    #: A job that `removeJob` reports as removed but that stays.
    stuck: str | None = None

    def ids(self, queue: jobs.V3Queue) -> tuple[list[str], list[str]]:
        schedulers, queued = self.held[queue.name]
        return sorted(schedulers), sorted(queued)

    def remove(self, found: jobs.Found) -> jobs.Removed:
        schedulers, queued = self.held[found.queue.name]
        for scheduler in found.schedulers:
            schedulers.discard(scheduler)
            queued -= {job for job in queued if job.startswith(f"repeat:{scheduler}:")}
        kept = self.running | self.scheduled | {self.stuck}
        queued -= {job for job in found.jobs if job not in kept}
        return jobs.Removed(
            found,
            tuple(job for job in found.jobs if job in self.running),
            tuple(job for job in found.jobs if job in self.scheduled),
        )


@dataclass
class FakeClock:
    """Seconds pass only in `sleep`. The worker lets its jobs go at `release`."""

    redis: FakeQueues
    release: float
    now: float = 0.0

    def sleep(self, seconds: float) -> None:
        self.now += seconds
        if self.now >= self.release:
            self.redis.running.clear()

    def clock(self) -> jobs.Clock:
        return jobs.Clock(now=lambda: self.now, sleep=self.sleep)


def _both() -> dict[jobs.Store, FakeQueues]:
    redis = FakeQueues(_union(_state(TENANT_A), _state(TENANT_B), UNTENANTED))
    return dict.fromkeys(jobs.Store, redis)


def test_the_plan_lists_every_scheduler_and_job_of_the_tenant_and_nothing_else() -> None:
    found = {f.queue.name: f for f in jobs.plan(TENANT_A, _both())}

    for name, (schedulers, queued) in _state(TENANT_A).items():
        assert set(found[name].schedulers) == schedulers, name
        assert set(found[name].jobs) == queued, name


def test_the_delete_removes_the_jobs_of_one_tenant_and_keeps_the_other_tenant() -> None:
    queues = _both()

    jobs.apply(TENANT_A, queues)

    assert queues[jobs.Store.ALERTS].held == _union(_state(TENANT_B), UNTENANTED)


RUNNING = f"repeat:nightly:{TENANT_A.hex}:1798081200000"


def test_the_delete_waits_for_a_held_job_and_removes_it_when_the_worker_lets_it_go() -> None:
    redis = FakeQueues(_union(_state(TENANT_A), _state(TENANT_B)), running={RUNNING})
    clock = FakeClock(redis, release=30)

    jobs.apply(TENANT_A, dict.fromkeys(jobs.Store, redis), clock.clock(), wait_secs=60)

    assert redis.held == _state(TENANT_B)
    assert 30 <= clock.now < 60


def test_a_job_that_a_worker_still_holds_at_the_limit_fails_the_delete() -> None:
    redis = FakeQueues(_union(_state(TENANT_A), _state(TENANT_B)), running={RUNNING})
    clock = FakeClock(redis, release=120)

    with pytest.raises(RuntimeError, match=f"still hold these jobs of the tenant after 60 s: {RUNNING}"):
        jobs.apply(TENANT_A, dict.fromkeys(jobs.Store, redis), clock.clock(), wait_secs=60)
    assert clock.now >= 60


def test_the_next_job_of_a_scheduler_that_stays_fails_the_delete() -> None:
    scheduled = f"repeat:rule:{TENANT_A.hex}:{RULE.hex}:1798020161076"
    redis = FakeQueues(_union(_state(TENANT_A), _state(TENANT_B)), scheduled={scheduled})

    with pytest.raises(RuntimeError, match=f"scheduler of the tenant still exists.*{scheduled}"):
        jobs.apply(TENANT_A, dict.fromkeys(jobs.Store, redis))


def test_a_job_that_stays_after_the_delete_fails_the_delete() -> None:
    redis = FakeQueues(_union(_state(TENANT_A), _state(TENANT_B)))
    redis.stuck = f"{TENANT_A.hex}-{NOTIFICATION.hex}"

    with pytest.raises(RuntimeError, match=redis.stuck):
        jobs.apply(TENANT_A, dict.fromkeys(jobs.Store, redis))


def test_a_store_with_no_redis_is_skipped_and_the_report_says_so() -> None:
    alerts_only: dict[jobs.Store, jobs.Queues] = {jobs.Store.ALERTS: FakeQueues(_state(TENANT_A))}

    found = jobs.plan(TENANT_A, alerts_only)
    text = jobs.report(found, [jobs.Store.SCORING], applied=False)

    assert [f.queue for f in found] == [EVALUATE, DELIVER]
    assert "V3_SCORING_REDIS_URL is not set" in text
    assert "1 schedulers and 3 jobs to remove" in text


@pytest.mark.parametrize(
    ("env", "expected"),
    [
        ({}, {}),
        ({"V3_ALERTS_REDIS_URL": "redis://a:6379"}, {jobs.Store.ALERTS: jobs.Connection("redis://a:6379", None)}),
        (
            {"V3_SCORING_REDIS_URL": "redis://s:6379", "V3_SCORING_REDIS_PASSWORD": "p"},
            {jobs.Store.SCORING: jobs.Connection("redis://s:6379", "p")},
        ),
    ],
)
def test_the_chart_env_names_the_redis_of_each_store(
    monkeypatch: pytest.MonkeyPatch, env: dict[str, str], expected: dict[jobs.Store, jobs.Connection]
) -> None:
    for store in jobs.Store:
        monkeypatch.delenv(store.env, raising=False)
        monkeypatch.delenv(store.password_env, raising=False)
    for key, value in env.items():
        monkeypatch.setenv(key, value)

    assert jobs.connections() == expected, f"should read: {env!r}"
