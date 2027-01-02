from __future__ import annotations

from collections.abc import Iterator, Mapping
from dataclasses import dataclass

import pytest
from scenario import CONNECTORS, Snapshot, build, load, seed_first_tenant, snapshot
from two_tenants import OTHER_TENANT, TENANT, Warehouse, open_warehouse


@dataclass(frozen=True)
class Builds:
    """Snapshots of each tenant built alone, then of both together: added, and then rebuilt."""

    alone: Mapping[str, Snapshot]
    added: Snapshot
    rebuilt: Snapshot


@pytest.fixture(scope="session")
def warehouse(tmp_path_factory: pytest.TempPathFactory) -> Iterator[Warehouse]:
    warehouse = open_warehouse(CONNECTORS, tmp_path_factory.mktemp("profile"))
    yield warehouse
    warehouse.client.close()


def _settled(warehouse: Warehouse) -> Snapshot:
    # INVARIANT: built twice. Some incremental relations settle only on their second build,
    # and the baseline must not count that as the other tenant's effect.
    build(warehouse)
    build(warehouse)
    return snapshot(warehouse)


@pytest.fixture(scope="session")
def builds(warehouse: Warehouse) -> Builds:
    warehouse.reset()
    seed_first_tenant(warehouse)
    first = _settled(warehouse)

    warehouse.reset()
    load(warehouse, OTHER_TENANT)
    other = _settled(warehouse)

    load(warehouse, TENANT)
    build(warehouse)
    added = snapshot(warehouse)

    build(warehouse, full_refresh=True)
    return Builds({TENANT: first, OTHER_TENANT: other}, added, snapshot(warehouse))
