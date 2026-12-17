"""Wiki edits of a person are their own tenant's, though another tenant shares every identifier.

The neighbour holds the same addresses, wiki source, page and revision keys. Resolution
binds the address to one person per tenant, edit sessions group one tenant's saves,
and a person of the neighbour is not readable here.
"""

from __future__ import annotations

import pytest
from insight_datapath.metric_expect import approx, one
from insight_datapath.spec_runner import NEIGHBOUR_TENANT, SpecRun
from insight_datapath.subjects import Subjects

pytestmark = pytest.mark.fixture

SPEC = "wiki_edits_beside_a_neighbour"
NEIGHBOUR = "../wiki/wiki_edits"

ERIN = "erin@example.com"
DAVE = "dave@example.com"
PERIOD = {"from": "2026-05-01", "to": "2026-05-10"}


def _edits(person_ids: list[str], views: list[dict[str, object]]) -> dict[str, object]:
    return {
        "url": "/v1/metric-results",
        "method": "POST",
        "body": {
            "entity": {"type": "person", "ids": person_ids},
            "period": PERIOD,
            "metrics": [
                {"metric_key": "wiki.edits", "views": views},
                {"metric_key": "wiki.pages_edited", "views": views},
            ],
        },
    }


def test_a_shared_revision_key_counts_only_this_tenants_saves(spec: SpecRun) -> None:
    """One save here; the neighbour's five saves of the same page under the same keys
    never become sessions of this tenant's erin."""
    r = spec.call(
        _edits(
            [ERIN], [{"view": "period"}, {"view": "peer"}, {"view": "timeseries", "bucket": "day"}]
        )
    )
    assert r.status == 200, r.payload

    for key in ["wiki.edits", "wiki.pages_edited"]:
        r.row(key, "period", entity_id=ERIN).equals(value=1)
        r.row(key, "peer", entity_id=ERIN).equals(
            target_value=1, p25=None, median=None, p75=None, min=None, max=None, n=1
        )
        points = one(r.series(key), entity_id=ERIN)["points"]
        assert float(one(points, bucket_start="2026-05-06")["value"]) == approx(1.0), (
            f"{key}: {points}"
        )


def test_a_person_of_the_neighbour_is_not_readable(spec: SpecRun, subjects: Subjects) -> None:
    """Dave exists only in the neighbour; no reader of this tenant reads his edits."""
    neighbour_ids = subjects.for_tenant(NEIGHBOUR_TENANT).person_ids([DAVE])
    assert DAVE in neighbour_ids, f"the neighbour minted no person for {DAVE}"

    status, payload = spec.caller.call_request(_edits([neighbour_ids[DAVE]], [{"view": "period"}]))

    assert status == 403, f"another tenant's person must be refused, got {status}: {payload!r}"
