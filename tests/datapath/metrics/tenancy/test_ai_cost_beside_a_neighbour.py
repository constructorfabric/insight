"""AI cost of a person is their own tenant's, though another tenant shares every identifier.

The neighbour holds the same address, Cursor source, daily report key and event key.
Resolution binds the address to one person per tenant, and the cost a person reads is
priced from their own tenant's events.
"""

from __future__ import annotations

import pytest
from insight_datapath.metric_expect import approx, one
from insight_datapath.spec_runner import NEIGHBOUR_TENANT, SpecRun
from insight_datapath.subjects import Subjects

pytestmark = pytest.mark.fixture

SPEC = "ai_cost_beside_a_neighbour"
NEIGHBOUR = "../ai/ai_cost"

ALICE = "alice@example.com"
BOB = "bob@example.com"
PERIOD = {"from": "2026-01-01", "to": "2026-01-31"}


def _cost(person_ids: list[str], views: list[dict[str, object]]) -> dict[str, object]:
    return {
        "url": "/v1/metric-results",
        "method": "POST",
        "body": {
            "entity": {"type": "person", "ids": person_ids},
            "period": PERIOD,
            "metrics": [{"metric_key": "ai.cost", "views": views}],
        },
    }


def test_a_shared_event_key_prices_only_this_tenants_usage(spec: SpecRun) -> None:
    """One 100-cent event here; the neighbour's $10.50 for alice under the same event
    key and report key never adds to it."""
    r = spec.call(
        _cost([ALICE], [{"view": "period"}, {"view": "breakdown", "dimensions": ["tool"]}])
    )
    assert r.status == 200, r.payload

    r.row("ai.cost", "period", entity_id=ALICE).equals(value=1.0)
    tools = r.breakdown("ai.cost")
    assert len(tools) == 1, f"tool groups: {tools}"
    by_tool = one(tools, entity_id=ALICE, dimensions={"key": "tool", "value": "cursor"})
    assert float(by_tool["value"]) == approx(1.0), f"cursor cost: {by_tool}"


def test_a_person_of_the_neighbour_is_not_readable(spec: SpecRun, subjects: Subjects) -> None:
    """Bob exists only in the neighbour; no reader of this tenant reads his cost."""
    neighbour_ids = subjects.for_tenant(NEIGHBOUR_TENANT).person_ids([BOB])
    assert BOB in neighbour_ids, f"the neighbour minted no person for {BOB}"

    status, payload = spec.caller.call_request(_cost([neighbour_ids[BOB]], [{"view": "period"}]))

    assert status == 403, f"another tenant's person must be refused, got {status}: {payload!r}"
