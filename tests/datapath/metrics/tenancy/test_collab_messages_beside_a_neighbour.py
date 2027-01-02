"""Messages of a person are their own tenant's, though another tenant shares every identifier.

The neighbour holds the same addresses, M365 source and report keys. Resolution binds
the address to one person per tenant, the peer pool gathers one tenant's department,
and a person of the neighbour is not readable here.
"""

from __future__ import annotations

import pytest
from insight_datapath.metric_expect import approx, one
from insight_datapath.spec_runner import NEIGHBOUR_TENANT, SpecRun
from insight_datapath.subjects import Subjects

pytestmark = pytest.mark.fixture

SPEC = "collab_messages_beside_a_neighbour"
NEIGHBOUR = "../collab/collab_messages"

ERIN = "erin@example.com"
DAVE = "dave@example.com"
PERIOD = {"from": "2026-12-01", "to": "2026-12-31"}


def _messages(person_ids: list[str], views: list[dict[str, object]]) -> dict[str, object]:
    return {
        "url": "/v1/metric-results",
        "method": "POST",
        "body": {
            "entity": {"type": "person", "ids": person_ids},
            "period": PERIOD,
            "metrics": [
                {"metric_key": "collab.messages_sent", "views": views},
                {"metric_key": "collab.chat_active_days", "views": views},
            ],
        },
    }


def test_a_shared_report_key_counts_only_this_tenants_messages(spec: SpecRun) -> None:
    """Five messages here; the neighbour's 50 under the same report key never join them,
    and her department here is herself alone."""
    r = spec.call(
        _messages(
            [ERIN],
            [{"view": "period"}, {"view": "peer"}, {"view": "breakdown", "dimensions": ["tool"]}],
        )
    )
    assert r.status == 200, r.payload

    for key, value in [("collab.messages_sent", 5), ("collab.chat_active_days", 1)]:
        r.row(key, "period", entity_id=ERIN).equals(value=value)
        r.row(key, "peer", entity_id=ERIN).equals(
            target_value=value, p25=None, median=None, p75=None, min=None, max=None, n=1
        )
        tools = r.breakdown(key)
        assert len(tools) == 1, f"{key} tool groups: {tools}"
        by_tool = one(tools, entity_id=ERIN, dimensions={"key": "tool", "value": "m365"})
        assert float(by_tool["value"]) == approx(float(value)), f"{key}: {by_tool}"


def test_a_person_of_the_neighbour_is_not_readable(spec: SpecRun, subjects: Subjects) -> None:
    """Dave exists only in the neighbour; no reader of this tenant reads his messages."""
    neighbour_ids = subjects.for_tenant(NEIGHBOUR_TENANT).person_ids([DAVE])
    assert DAVE in neighbour_ids, f"the neighbour minted no person for {DAVE}"

    status, payload = spec.caller.call_request(
        _messages([neighbour_ids[DAVE]], [{"view": "period"}])
    )

    assert status == 403, f"another tenant's person must be refused, got {status}: {payload!r}"
