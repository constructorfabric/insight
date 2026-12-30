"""Bug share stays empty when every close has an unmapped issue type.

Alice closes three Incident issues. The tenant maps no row for that type and
defaults unmapped types to unknown, so bug share has no classified numerator
and serves null while the close count is 3.
"""

from __future__ import annotations

import pytest
from insight_datapath.spec_runner import SpecRun

pytestmark = pytest.mark.fixture

SPEC = "tasks_unmapped_bug_share"

ALICE = "alice@example.com"


def test_unmapped_closes_leave_bug_share_empty(spec: SpecRun) -> None:
    """Three closes of an unmapped type count as closed and unclassified, and
    bug share stays empty."""
    r = spec.call(
        {
            "url": "/v1/metric-results",
            "method": "POST",
            "body": {
                "entity": {"type": "person", "ids": [ALICE]},
                "period": {"from": "2026-06-20", "to": "2026-06-30"},
                "metrics": [
                    {"metric_key": "tasks.closed", "views": [{"view": "period"}]},
                    {"metric_key": "tasks.closed_unknown", "views": [{"view": "period"}]},
                    {"metric_key": "tasks.bugs_ratio", "views": [{"view": "period"}]},
                ],
            },
        }
    )
    assert r.status == 200
    r.row("tasks.closed", "period", entity_id=ALICE).equals(value=3)
    r.row("tasks.closed_unknown", "period", entity_id=ALICE).equals(value=3)
    r.row("tasks.bugs_ratio", "period", entity_id=ALICE).equals(value=None)
