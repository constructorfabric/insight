"""Task estimation accuracy per person, with the department distribution as the peer view.

Bronze: closed Jira issues whose changelog carries the close transition together with
timeoriginalestimate and timespent (neither is on the issue snapshot), plus BambooHR
employees placing the five members in one Engineering department. Gold serves
accuracy = 100 - |100 - 100 * spent / estimate|, clamped, per person over the window;
the peer view is the department distribution, and an empty window serves null.
"""

from __future__ import annotations

import pytest
from insight_datapath.metric_expect import approx, one
from insight_datapath.spec_runner import SpecRun

pytestmark = [pytest.mark.fixture, pytest.mark.shared_dataset]

SPEC = "tasks_estimation_accuracy"

ERIN = "erin@example.com"


def test_tasks_estimation_accuracy(spec: SpecRun) -> None:
    """Each member closes one issue on Dec 25 with a 10h estimate, and overruns and
    underruns cost the same: 14h, 7h, 12h, 9h and 10h spread {60,70,80,90,100}."""
    r = spec.call(
        {
            "url": "/v1/metric-results",
            "method": "POST",
            "body": {
                "entity": {"type": "person", "ids": [ERIN]},
                "period": {"from": "2026-12-20", "to": "2026-12-31"},
                "metrics": [
                    {
                        "metric_key": "tasks.estimation_accuracy",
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

    r.row("tasks.estimation_accuracy", "period", entity_id=ERIN).equals(value=100)
    r.row("tasks.estimation_accuracy", "peer", entity_id=ERIN).equals(
        target_value=100, p25=70, median=80, p75=90, min=60, max=100, n=5
    )
    points = one(r.series("tasks.estimation_accuracy"), entity_id=ERIN)["points"]
    assert float(one(points, bucket_start="2026-12-25")["value"]) == approx(100.0)


@pytest.mark.parametrize(
    ("day", "value"),
    [
        pytest.param("2026-12-26", None, id="more than twice the estimate does not count"),
        pytest.param(
            "2026-11-10", 40, id="less than half counts, an issue without logged time does not"
        ),
        pytest.param("2026-11-12", 0, id="exactly twice the estimate counts"),
        pytest.param("2026-11-14", None, id="a day without logged time does not count"),
    ],
)
def test_the_time_spent_decides_which_days_count(
    spec: SpecRun, day: str, value: int | None
) -> None:
    r = spec.call(
        {
            "url": "/v1/metric-results",
            "method": "POST",
            "body": {
                "entity": {"type": "person", "ids": [ERIN]},
                "period": {"from": day, "to": day},
                "metrics": [
                    {"metric_key": "tasks.estimation_accuracy", "views": [{"view": "period"}]}
                ],
            },
        }
    )
    assert r.status == 200
    r.row("tasks.estimation_accuracy", "period", entity_id=ERIN).equals(value=value)


def test_tasks_estimation_accuracy_empty_window(spec: SpecRun) -> None:
    """A window with no closed issues serves an honest null, not a zero."""
    r = spec.call(
        {
            "url": "/v1/metric-results",
            "method": "POST",
            "body": {
                "entity": {"type": "person", "ids": [ERIN]},
                "period": {"from": "2025-01-01", "to": "2025-01-31"},
                "metrics": [
                    {"metric_key": "tasks.estimation_accuracy", "views": [{"view": "period"}]}
                ],
            },
        }
    )
    assert r.status == 200
    r.row("tasks.estimation_accuracy", "period", entity_id=ERIN).equals(value=None)
