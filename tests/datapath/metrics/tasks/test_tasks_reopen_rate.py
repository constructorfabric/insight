"""Task reopen rate, served per person over a window, with the department peer view.

Bronze: Jira closed issues, their status-change history (close/reopen chains) and
users; BambooHR employees give the Engineering cohort. Silver derives one close or
reopen event per transition. Gold serves 100 * reopens / closes per person, gated
to at least 5 closes. A member with closes and no reopens rates 0 and stays in the
pool, so the pool has 5 people and the peer view reports quartiles. A member with
no closes still has no value.
"""

from __future__ import annotations

from typing import Any

import pytest
from insight_datapath.metric_expect import approx, one
from insight_datapath.spec_runner import SpecRun

pytestmark = [pytest.mark.fixture, pytest.mark.shared_dataset]

SPEC = "tasks_reopen_rate"

ALICE = "alice@example.com"
BOB = "bob@example.com"
CAROL = "carol@example.com"
ERIN = "erin@example.com"


def test_tasks_reopen_rate(spec: SpecRun) -> None:
    """Alice's five closes and no reopen rate 0, and she stays in the pool of 5.
    Erin rates 80. The pool meets the peer minimum, so quartiles are 20, 40 and 60.
    Per day a reopened close rates 100, a close with no reopen rates 0, and a day
    with no close counts nothing at all."""
    r = spec.call(
        {
            "url": "/v1/metric-results",
            "method": "POST",
            "body": {
                "entity": {"type": "person", "ids": [ALICE, BOB, ERIN]},
                "period": {"from": "2026-03-20", "to": "2026-03-31"},
                "metrics": [
                    {
                        "metric_key": "tasks.reopen_rate",
                        "views": [
                            {"view": "period"},
                            {"view": "peer"},
                            {"view": "timeseries", "bucket": "day"},
                        ],
                    }
                ],
            },
        }
    )
    assert r.status == 200

    r.row("tasks.reopen_rate", "period", entity_id=ALICE).equals(value=0)
    r.row("tasks.reopen_rate", "period", entity_id=BOB).equals(value=20)
    r.row("tasks.reopen_rate", "period", entity_id=ERIN).equals(value=80)
    r.row("tasks.reopen_rate", "peer", entity_id=ERIN).equals(
        target_value=80, p25=20, median=40, p75=60, min=0, max=80, n=5
    )
    # ROE-1 closes on the odd days 03-21..03-29 and reopens on the even ones between,
    # so the last close is the one never undone and 03-30 holds no close at all.
    points = one(r.series("tasks.reopen_rate"), entity_id=ERIN)["points"]
    assert one(points, bucket_start="2026-03-21")["value"] == approx(100.0)

    undone = one(points, bucket_start="2026-03-29")
    assert undone["value"] == approx(0.0), f"a close with no reopen rates 0: {undone!r}"
    assert undone["denominator"] == approx(1.0), f"the close it counted is gone: {undone!r}"
    assert undone["numerator"] == approx(0.0), f"the missing numerator is 0: {undone!r}"

    quiet = one(points, bucket_start="2026-03-30")
    assert quiet["value"] is None and "denominator" not in quiet, (
        f"a day with no close counts nothing: {quiet!r}"
    )


def test_tasks_reopen_rate_empty_window(spec: SpecRun) -> None:
    """A window with no closes serves an honest null, not a zero."""
    r = spec.call(
        {
            "url": "/v1/metric-results",
            "method": "POST",
            "body": {
                "entity": {"type": "person", "ids": [ERIN]},
                "period": {"from": "2025-01-01", "to": "2025-01-31"},
                "metrics": [{"metric_key": "tasks.reopen_rate", "views": [{"view": "period"}]}],
            },
        }
    )
    assert r.status == 200
    r.row("tasks.reopen_rate", "period", entity_id=ERIN).equals(value=None)


@pytest.mark.parametrize(
    ("email", "asked", "served", "issues"),
    [
        (CAROL, {}, "counted", {"ROC2": (1, 2), "ROC3": (1, 2)}),
        (CAROL, {"records": "counted"}, "counted", {"ROC2": (1, 2), "ROC3": (1, 2)}),
        (CAROL, {"records": "all"}, "all", {"ROC1": (0, 1), "ROC2": (1, 2), "ROC3": (1, 2)}),
        (CAROL, {"search": "ROC1"}, "counted", {}),
        (CAROL, {"records": "all", "search": "ROC1"}, "all", {"ROC1": (0, 1)}),
        (ALICE, {}, "counted", {}),
        (
            ALICE,
            {"records": "all"},
            "all",
            {"ROA1": (0, 1), "ROA2": (0, 1), "ROA3": (0, 1), "ROA4": (0, 1), "ROA5": (0, 1)},
        ),
    ],
)
def test_the_evidence_opens_on_the_reopened_issues(
    spec: SpecRun,
    email: str,
    asked: dict[str, Any],
    served: str,
    issues: dict[str, tuple[int, int]],
) -> None:
    """Each issue has its reopens and its closes. One row per page, so the cursor
    walks the same issues that the page lists."""
    rows: list[dict[str, Any]] = []
    cursor: str | None = None
    for _ in range(len(issues) + 1):
        r = spec.call(
            {
                "url": "/v1/metric-drilldown",
                "method": "POST",
                "body": {
                    "metric_key": "tasks.reopen_rate",
                    "entity": {"type": "person", "id": email},
                    "period": {"from": "2026-03-20", "to": "2026-03-31"},
                    "limit": 1,
                    **asked,
                    **({"cursor": cursor} if cursor else {}),
                },
            }
        )
        assert r.status == 200, r.payload
        assert r.payload["selection"]["records"] == served
        rows.extend(row["values"] for row in r.payload["rows"])
        cursor = r.payload["next_cursor"]
        if cursor is None:
            break

    assert cursor is None, f"more pages than issues: {rows}"
    assert len(rows) == len(issues), rows
    assert {row["ref"]: (row["numerator"], row["denominator"]) for row in rows} == issues
