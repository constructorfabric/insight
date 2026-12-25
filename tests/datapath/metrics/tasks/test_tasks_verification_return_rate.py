"""Verification return rate and the closes the reopen rate counts, for a Jira tenant
that names its cancelled and verification statuses."""

from __future__ import annotations

import pytest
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
