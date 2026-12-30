"""Zero-percent task ratios when every close misses the metric condition.

Alice closes three late Task issues that carry a due date. On-time delivery,
due-date compliance and bug share then have a denominator and a zero numerator,
so each ratio is 0. A window with no closes still serves null.
"""

from __future__ import annotations

import pytest
from insight_datapath.spec_runner import SpecRun

pytestmark = pytest.mark.fixture

SPEC = "tasks_zero_share"

ALICE = "alice@example.com"


def test_late_non_bug_closes_serve_zero_percent(spec: SpecRun) -> None:
    """Three late Task closes with a due date rate 0% on-time, 0% due-date
    compliance and 0% bug share."""
    r = spec.call(
        {
            "url": "/v1/metric-results",
            "method": "POST",
            "body": {
                "entity": {"type": "person", "ids": [ALICE]},
                "period": {"from": "2026-06-20", "to": "2026-06-30"},
                "metrics": [
                    {"metric_key": "tasks.closed", "views": [{"view": "period"}]},
                    {"metric_key": "tasks.on_time_delivery", "views": [{"view": "period"}]},
                    {"metric_key": "tasks.due_date_compliance", "views": [{"view": "period"}]},
                    {"metric_key": "tasks.bugs_ratio", "views": [{"view": "period"}]},
                ],
            },
        }
    )
    assert r.status == 200
    r.row("tasks.closed", "period", entity_id=ALICE).equals(value=3)
    r.row("tasks.on_time_delivery", "period", entity_id=ALICE).equals(value=0)
    r.row("tasks.due_date_compliance", "period", entity_id=ALICE).equals(value=0)
    r.row("tasks.bugs_ratio", "period", entity_id=ALICE).equals(value=0)


def test_zero_share_metrics_stay_empty_when_nothing_closed(spec: SpecRun) -> None:
    """A window with no closes serves null, not 0%, for the three ratios."""
    r = spec.call(
        {
            "url": "/v1/metric-results",
            "method": "POST",
            "body": {
                "entity": {"type": "person", "ids": [ALICE]},
                "period": {"from": "2025-01-01", "to": "2025-01-31"},
                "metrics": [
                    {"metric_key": "tasks.on_time_delivery", "views": [{"view": "period"}]},
                    {"metric_key": "tasks.due_date_compliance", "views": [{"view": "period"}]},
                    {"metric_key": "tasks.bugs_ratio", "views": [{"view": "period"}]},
                ],
            },
        }
    )
    assert r.status == 200
    r.row("tasks.on_time_delivery", "period", entity_id=ALICE).equals(value=None)
    r.row("tasks.due_date_compliance", "period", entity_id=ALICE).equals(value=None)
    r.row("tasks.bugs_ratio", "period", entity_id=ALICE).equals(value=None)
