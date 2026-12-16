"""Taking a card off a board ends the status it was last seen in.

`stale_in_progress` counts only issues whose current status category is
in_progress. With the removal in the journal, the removed card holds no board
status and drops out, and only the control card that stays in In progress counts:
the window reads 1. Without the removal, both cards count and the window reads 2.

`flow_efficiency` looks like the natural measure and is not: it is stamped on
`final_close_at` and sums only spans starting before the close, so an issue that
never closes has no value at all regardless of its spans.
"""

from __future__ import annotations

import pytest
from insight_datapath.spec_runner import SpecRun

pytestmark = [pytest.mark.fixture, pytest.mark.shared_dataset]

SPEC = "github_tasks_board_removal"

CAROL = "carol@example.com"


def test_removing_a_card_ends_its_in_progress_status(spec: SpecRun) -> None:
    """The removed card drops out and the control card still counts."""
    r = spec.call(
        {
            "url": "/v1/metric-results",
            "method": "POST",
            "body": {
                "entity": {"type": "person", "ids": [CAROL]},
                "period": {"from": "2026-03-01", "to": "2026-03-31"},
                "metrics": [
                    {"metric_key": "tasks.stale_in_progress", "views": [{"view": "period"}]},
                ],
            },
        }
    )
    assert r.status == 200

    r.row("tasks.stale_in_progress", "period", entity_id=CAROL).equals(value=1)
