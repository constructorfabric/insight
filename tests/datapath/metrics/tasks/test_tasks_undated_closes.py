"""On-time delivery and due-date compliance stay empty when no close has a due date.

Alice closes three Task issues with no due date. Both ratios have nothing dated
to score, so each serves null while the close count is 3.
"""

from __future__ import annotations

import pytest
from insight_datapath.spec_runner import SpecRun

pytestmark = pytest.mark.fixture

SPEC = "tasks_undated_closes"

ALICE = "alice@example.com"


def test_undated_closes_leave_due_date_ratios_empty(spec: SpecRun) -> None:
    """Three closes with no due date count as closed and leave both due-date
    ratios empty."""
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
                ],
            },
        }
    )
    assert r.status == 200
    r.row("tasks.closed", "period", entity_id=ALICE).equals(value=3)
    r.row("tasks.on_time_delivery", "period", entity_id=ALICE).equals(value=None)
    r.row("tasks.due_date_compliance", "period", entity_id=ALICE).equals(value=None)
