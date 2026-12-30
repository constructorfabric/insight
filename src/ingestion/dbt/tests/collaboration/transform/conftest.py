from __future__ import annotations

import sys
from collections.abc import Iterator, Sequence
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from two_tenants import SOURCE, Warehouse, open_warehouse  # noqa: E402

# INVARIANT: gold collab reads BambooHR working hours; zoom reads zoom-joined meetings.
CONNECTORS = ("m365", "outlook-calendar", "slack", "zoom", "zoom-joined", "zulip-proxy", "bamboohr")
GOLD = "+collab_metric_observations"
EMAIL = "member@example.com"


def key(tenant: str | None, *parts: str) -> str:
    return "-".join((str(tenant), SOURCE, *parts))


def gold(case: Warehouse, measures: Sequence[str]) -> dict[str, list[dict[str, object]]]:
    """Gold values per tenant for the named measures, summed over dimensions and accounts."""
    return case.by_tenant(
        "SELECT insight_tenant_id, entity_id, toString(metric_date) AS day, measure_key, toFloat64(sum(value)) AS value"
        " FROM insight.collab_metric_observations"
        f" WHERE measure_key IN ({', '.join(repr(m) for m in measures)})"
        " GROUP BY insight_tenant_id, entity_id, day, measure_key"
        " ORDER BY insight_tenant_id, entity_id, day, measure_key"
    )


@pytest.fixture(scope="session")
def warehouse(tmp_path_factory: pytest.TempPathFactory) -> Iterator[Warehouse]:
    warehouse = open_warehouse(CONNECTORS, tmp_path_factory.mktemp("profile"))
    yield warehouse
    warehouse.client.close()


@pytest.fixture
def case(warehouse: Warehouse) -> Warehouse:
    warehouse.reset()
    return warehouse
