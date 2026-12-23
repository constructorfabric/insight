from __future__ import annotations

import sys
from collections.abc import Iterator
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from two_tenants import Warehouse, open_warehouse  # noqa: E402

# INVARIANT: github__account_emails also reads the directory connector's bronze.
CONNECTORS = ("github", "github-directory", "gitlab", "bitbucket-cloud")


@pytest.fixture(scope="session")
def warehouse(tmp_path_factory: pytest.TempPathFactory) -> Iterator[Warehouse]:
    warehouse = open_warehouse(CONNECTORS, tmp_path_factory.mktemp("profile"))
    yield warehouse
    warehouse.client.close()


@pytest.fixture
def case(warehouse: Warehouse) -> Warehouse:
    warehouse.reset()
    return warehouse
