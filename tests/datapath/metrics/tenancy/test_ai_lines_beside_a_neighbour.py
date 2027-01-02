"""AI lines of a person are their own tenant's, though another tenant shares every identifier.

The neighbour holds the same address, Cursor source, Cursor user id and report key.
Resolution binds the address to one person per tenant, the peer pool gathers one
tenant's department, and a person of the neighbour is not readable here.
"""

from __future__ import annotations

import pytest
from insight_datapath.metric_expect import approx, one
from insight_datapath.spec_runner import NEIGHBOUR_TENANT, SpecRun
from insight_datapath.subjects import Subjects

pytestmark = pytest.mark.fixture

SPEC = "ai_lines_beside_a_neighbour"
NEIGHBOUR = "../ai/ai_lines"

ALICE = "alice@example.com"
BOB = "bob@example.com"
PERIOD = {"from": "2026-01-01", "to": "2026-01-31"}
VIEWS = [
    {"view": "period"},
    {"view": "peer"},
    {"view": "breakdown", "dimensions": ["tool"]},
]


def _lines(person_ids: list[str], views: list[dict[str, object]]) -> dict[str, object]:
    return {
        "url": "/v1/metric-results",
        "method": "POST",
        "body": {
            "entity": {"type": "person", "ids": person_ids},
            "period": PERIOD,
            "metrics": [
                {"metric_key": "ai.accepted_lines", "views": views},
                {"metric_key": "ai.removed_lines", "views": views},
            ],
        },
    }


def test_a_shared_address_reads_only_this_tenants_lines(spec: SpecRun) -> None:
    """Alice accepts 7 and removes 1 here; the neighbour's 40 and 8 under the same
    report key never join them, and her department here is herself alone."""
    r = spec.call(_lines([ALICE], VIEWS))
    assert r.status == 200, r.payload

    for key, value in [("ai.accepted_lines", 7), ("ai.removed_lines", 1)]:
        r.row(key, "period", entity_id=ALICE).equals(value=value)
        r.row(key, "peer", entity_id=ALICE).equals(
            target_value=value, p25=None, median=None, p75=None, min=None, max=None, n=1
        )
        tools = r.breakdown(key)
        assert len(tools) == 1, f"{key} tool groups: {tools}"
        by_tool = one(tools, entity_id=ALICE, dimensions={"key": "tool", "value": "cursor"})
        assert float(by_tool["value"]) == approx(float(value)), f"{key}: {by_tool}"


def test_a_person_of_the_neighbour_is_not_readable(spec: SpecRun, subjects: Subjects) -> None:
    """Bob exists only in the neighbour; no reader of this tenant reads his lines."""
    neighbour_ids = subjects.for_tenant(NEIGHBOUR_TENANT).person_ids([BOB])
    assert BOB in neighbour_ids, f"the neighbour minted no person for {BOB}"

    status, payload = spec.caller.call_request(_lines([neighbour_ids[BOB]], [{"view": "period"}]))

    assert status == 403, f"another tenant's person must be refused, got {status}: {payload!r}"
