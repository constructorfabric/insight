"""External Zoom meetings count as kind `zoom_external` and add to meeting hours."""

from __future__ import annotations

import pytest
from insight_datapath.metric_expect import MetricResponse
from insight_datapath.spec_runner import SpecRun

pytestmark = [pytest.mark.fixture, pytest.mark.shared_dataset]

SPEC = "collab_meetings_zoom_external"

ALICE = "alice@example.com"
DAY = ("2026-12-10", "2026-12-10")


def _request(metric_key: str, dimension: str | None = None) -> dict[str, object]:
    views: list[dict[str, object]] = [{"view": "period"}]
    if dimension:
        views.append({"view": "breakdown", "dimensions": [dimension]})
    return {
        "url": "/v1/metric-results",
        "method": "POST",
        "body": {
            "entity": {"type": "person", "ids": [ALICE]},
            "period": {"from": DAY[0], "to": DAY[1]},
            "metrics": [{"metric_key": metric_key, "views": views}],
        },
    }


def _expect_kinds(r: MetricResponse, expected: dict[str, int]) -> None:
    for kind, value in expected.items():
        r.row(
            "collab.meetings_count",
            "breakdown",
            entity_id=ALICE,
            dimensions={"key": "kind", "value": kind},
        ).equals(value=value)
    served = len(r.breakdown("collab.meetings_count"))
    assert served == len(expected), f"should serve only the counted kinds: {served}"


def test_external_meetings_count_once_with_their_own_kind(spec: SpecRun) -> None:
    r = spec.call(_request("collab.meetings_count", dimension="kind"))
    assert r.status == 200, "should answer 200 for the meeting count by kind"
    r.row("collab.meetings_count", "period", entity_id=ALICE).equals(value=3)
    _expect_kinds(r, {"zoom": 1, "zoom_external": 2})


def test_external_meeting_time_adds_to_meeting_hours_once_per_person(spec: SpecRun) -> None:
    r = spec.call(_request("collab.meeting_hours"))
    assert r.status == 200, "should answer 200 for meeting hours"
    r.row("collab.meeting_hours", "period", entity_id=ALICE).equals(value=1.5)
