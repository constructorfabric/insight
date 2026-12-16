from __future__ import annotations

import pytest
from walk_order import QUARTER_HOUR_SECS, ring_size, walk


def row(tenant: str, connector: str, source_id: str = "") -> list[str]:
    secret = f"{connector}-{source_id}" if source_id else ""
    return [connector, "dir", "1", "nocode", "", "", "bronze", source_id, secret, "", tenant]


def starts(rows: list[list[str]], quarter_hours: range) -> set[str]:
    return {walk(rows, quarter * QUARTER_HOUR_SECS)[0][8] for quarter in quarter_hours}


@pytest.mark.parametrize("count", range(1, 13))
@pytest.mark.parametrize("step", [1, 2, 4, 8, 96], ids=["15m", "30m", "1h", "2h", "1d"])
def test_each_instance_starts_the_walk_within_one_turn_of_the_ring(count: int, step: int) -> None:
    rows = [row("tenant-a", f"connector-{index:02}", "main") for index in range(count)]
    ticks = range(12345, 12345 + step * ring_size(count), step)

    assert starts(rows, ticks) == {f"connector-{index:02}-main" for index in range(count)}, f"should reach: {count}"


def test_the_rows_of_a_tenant_stay_together_in_the_order_of_the_plan_from_the_start() -> None:
    plan = [
        row("", "orphan", "main"),
        row("tenant-a", "alpha", "one"),
        row("tenant-a", "beta"),
        row("tenant-a", "gamma", "two"),
        row("tenant-b", "delta", "three"),
    ]

    walked = walk(plan, 1 * QUARTER_HOUR_SECS)

    assert walk(plan, 0) == plan[1:]
    assert [(r[10], r[0]) for r in walked] == [
        ("tenant-a", "beta"),
        ("tenant-a", "gamma"),
        ("tenant-a", "alpha"),
        ("tenant-b", "delta"),
    ]
