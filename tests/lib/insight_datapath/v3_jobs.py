"""insight-v3-core BullMQ jobs of a tenant in the Redis of an instance.

The jobs go to a Redis database that no insight-v3-core worker reads, so no worker
runs or removes them during a test. The ids are the ids insight-v3-core gives them
(`src/backend/services/insight-v3-core/src/store/{alert_schedule,scoring_schedule}.rs`).
"""

from __future__ import annotations

import asyncio
import uuid

from bullmq import Queue
from redis import Redis
from redis.asyncio import Redis as AsyncRedis

from insight_datapath.instance import InstanceConfig

#: insight-v3-core uses database 0.
DATABASE = 9
EVALUATE = "insight-v3-alerts-evaluate"
DELIVER = "insight-v3-alerts-deliver"
NIGHTLY = "insight-v3-scoring-nightly"
QUEUES = (EVALUATE, DELIVER, NIGHTLY)
#: Rule and notification ids repeat across tenants.
RULE = uuid.UUID("11111111-0000-4000-8000-000000000001")
NOTIFICATION = uuid.UUID("22222222-0000-4000-8000-000000000002")
HOUR_MS = 3_600_000
_SORTED_STATES = ("repeat", "delayed", "prioritized", "completed", "failed", "waiting-children")
_LISTED_STATES = ("wait", "paused", "active")


def url(cfg: InstanceConfig) -> str:
    if cfg.redis_port is None:
        raise AssertionError(
            f"{cfg.source} names no REDIS_PORT: the instance publishes no Redis to reach"
        )
    return f"redis://{cfg.redis_host}:{cfg.redis_port}/{DATABASE}"


def seed(cfg: InstanceConfig, tenant: uuid.UUID) -> None:
    """An alert check, two queued notifications and the nightly run of the tenant."""
    asyncio.run(_seed(url(cfg), tenant))


async def _seed(address: str, tenant: uuid.UUID) -> None:
    client = AsyncRedis.from_url(address, decode_responses=True)
    evaluate, deliver, nightly = (Queue(name, {"connection": client}) for name in QUEUES)
    t = tenant.hex
    try:
        await evaluate.upsertJobScheduler(
            f"rule:{t}:{RULE.hex}",
            {"every": HOUR_MS},
            "evaluate",
            {"tenant": str(tenant), "rule_id": str(RULE), "revision": 1},
        )
        for notification, delay in ((NOTIFICATION, HOUR_MS), (RULE, 0)):
            await deliver.add(
                "deliver",
                {"tenant": str(tenant), "notification_id": str(notification)},
                {"jobId": f"{t}-{notification.hex}", "delay": delay},
            )
        await nightly.upsertJobScheduler(
            f"nightly:{t}", {"pattern": "0 3 * * *"}, "score", {"tenant": str(tenant)}
        )
    finally:
        await client.aclose()


def hold(cfg: InstanceConfig, tenant: uuid.UUID) -> str:
    """Take the waiting notification of the tenant as a worker does: active list plus a lock. Its job id."""
    job = f"{tenant.hex}-{RULE.hex}"
    client = Redis.from_url(url(cfg), decode_responses=True)
    try:
        if not client.lrem(f"bull:{DELIVER}:wait", 1, job):
            raise AssertionError(f"{job} is not waiting in {DELIVER}")
        client.lpush(f"bull:{DELIVER}:active", job)
        client.set(f"bull:{DELIVER}:{job}:lock", "test-worker-token", px=HOUR_MS)
        return job
    finally:
        client.close()


def let_go(cfg: InstanceConfig, job: str) -> None:
    """The worker ends the held job: its lock goes."""
    client = Redis.from_url(url(cfg), decode_responses=True)
    try:
        client.delete(f"bull:{DELIVER}:{job}:lock")
    finally:
        client.close()


def state(cfg: InstanceConfig) -> dict[str, frozenset[str]]:
    """The scheduler and job ids of each queue, read from the BullMQ keys."""
    client = Redis.from_url(url(cfg), decode_responses=True)
    try:
        found: dict[str, frozenset[str]] = {}
        for queue in QUEUES:
            ids = {i for s in _SORTED_STATES for i in client.zrange(f"bull:{queue}:{s}", 0, -1)}
            ids |= {i for s in _LISTED_STATES for i in client.lrange(f"bull:{queue}:{s}", 0, -1)}
            found[queue] = frozenset(ids)
        return found
    finally:
        client.close()


def of_tenant(found: dict[str, frozenset[str]], tenant: uuid.UUID) -> dict[str, frozenset[str]]:
    return {queue: frozenset(i for i in ids if tenant.hex in i) for queue, ids in found.items()}


def clear(cfg: InstanceConfig) -> None:
    asyncio.run(_clear(url(cfg)))


async def _clear(address: str) -> None:
    client = AsyncRedis.from_url(address, decode_responses=True)
    try:
        for name in QUEUES:
            await Queue(name, {"connection": client}).obliterate(force=True)
    finally:
        await client.aclose()
