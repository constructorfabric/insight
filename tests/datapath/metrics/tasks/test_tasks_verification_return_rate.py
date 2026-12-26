"""Verification return rate and the closes the reopen rate counts, for a Jira tenant
that names its cancelled and verification statuses."""

from __future__ import annotations

import pytest
from insight_datapath.metric_expect import approx, one
from insight_datapath.spec_runner import SpecRun

pytestmark = [pytest.mark.fixture, pytest.mark.shared_dataset]

SPEC = "tasks_verification_return_rate"

ALICE = "alice@example.com"
BOB = "bob@example.com"
CAROL = "carol@example.com"


@pytest.mark.parametrize(
    ("metric_key", "person", "value"),
    [
        ("tasks.verification_return_rate", ALICE, 25),
        ("tasks.verification_return_rate", BOB, None),
        ("tasks.reopen_rate", ALICE, 0),
        ("tasks.reopen_rate", BOB, 25),
        ("tasks.reopen_rate", CAROL, None),
    ],
)
def test_returned_work_counts_for_the_person_who_handed_it_over(
    spec: SpecRun, metric_key: str, person: str, value: float | None
) -> None:
    r = spec.call(
        {
            "url": "/v1/metric-results",
            "method": "POST",
            "body": {
                "entity": {"type": "person", "ids": [person]},
                "period": {"from": "2026-03-20", "to": "2026-03-31"},
                "metrics": [{"metric_key": metric_key, "views": [{"view": "period"}]}],
            },
        }
    )
    assert r.status == 200

    r.row(metric_key, "period", entity_id=person).equals(value=value)


def test_a_verification_result_counts_on_the_day_it_leaves_verification(spec: SpecRun) -> None:
    r = spec.call(
        {
            "url": "/v1/metric-results",
            "method": "POST",
            "body": {
                "entity": {"type": "person", "ids": [ALICE]},
                "period": {"from": "2026-03-20", "to": "2026-03-31"},
                "metrics": [
                    {
                        "metric_key": "tasks.verification_return_rate",
                        "views": [{"view": "peer"}, {"view": "timeseries", "bucket": "day"}],
                    }
                ],
            },
        }
    )
    assert r.status == 200

    r.row("tasks.verification_return_rate", "peer", entity_id=ALICE).equals(
        target_value=25, p25=None, median=None, p75=None, min=None, max=None, n=1
    )

    points = one(r.series("tasks.verification_return_rate"), entity_id=ALICE)["points"]
    assert one(points, bucket_start="2026-03-21")["value"] is None
    assert one(points, bucket_start="2026-03-22")["value"] == approx(50.0)
    assert one(points, bucket_start="2026-03-23")["value"] == approx(0.0)
    assert one(points, bucket_start="2026-03-24")["value"] == approx(0.0)
