from __future__ import annotations

from collections.abc import Iterator
from dataclasses import dataclass

import pytest
from scenario import CONNECTORS, Snapshot, build, clone_to_other_tenant, seed_first_tenant, snapshot
from two_tenants import Warehouse, open_warehouse


@dataclass(frozen=True)
class Builds:
    """Snapshots of one dataset: the first tenant alone, then with its clone added and then rebuilt."""

    alone: Snapshot
    added: Snapshot
    rebuilt: Snapshot


@pytest.fixture(scope="session")
def warehouse(tmp_path_factory: pytest.TempPathFactory) -> Iterator[Warehouse]:
    warehouse = open_warehouse(CONNECTORS, tmp_path_factory.mktemp("profile"))
    yield warehouse
    warehouse.client.close()


@pytest.fixture(scope="session")
def builds(warehouse: Warehouse) -> Builds:
    warehouse.reset()
    seed_first_tenant(warehouse)
    # INVARIANT: built twice. Some incremental relations settle only on their second build,
    # and the baseline must not count that as the second tenant's effect.
    build(warehouse)
    build(warehouse)
    alone = snapshot(warehouse)

    clone_to_other_tenant(warehouse)
    build(warehouse)
    added = snapshot(warehouse)

    build(warehouse, full_refresh=True)
    return Builds(alone, added, snapshot(warehouse))
