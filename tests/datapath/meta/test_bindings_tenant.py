"""An operator binds only the accounts of its own tenant.

Two tenants hold an account that claims the same address. An alias in one tenant
finds the account of that tenant alone, so a binding never reaches across tenants.
"""

from __future__ import annotations

import uuid
from collections.abc import Iterator
from typing import Any, cast

import pytest
from insight_datapath import clickhouse as ch
from insight_datapath.bindings import Bindings, wire_account
from insight_datapath.dbt_runner import DbtRunner
from insight_datapath.instance import InstanceConfig

FIRST = "1ead0000-0000-4000-8000-000000000001"
SECOND = "1ead0000-0000-4000-8000-000000000002"
SOURCE = "00000000-0000-4000-8000-00000000b1d0"
ADDRESS = "shared.alias@example.com"


@pytest.fixture
def two_tenants_claiming_one_address(
    instance_cfg: InstanceConfig, dbt_runner: DbtRunner
) -> Iterator[dict[str, str]]:
    """One account in each tenant that claims ADDRESS; removed after the test."""
    del dbt_runner  # The closure build creates `identity.identity_inputs`.
    accounts = {tenant: f"account-{uuid.uuid4().hex[:8]}" for tenant in (FIRST, SECOND)}
    rows = ", ".join(
        f"({ch.literal(f'bindings-probe-{account}')}, {ch.literal(tenant)}, "
        f"{ch.literal(SOURCE)}, 'github', {ch.literal(account)}, 'email', "
        f"{ch.literal(ADDRESS)}, 'email', 'UPSERT', now64(3), 1)"
        for tenant, account in accounts.items()
    )
    ch.execute(
        instance_cfg,
        "INSERT INTO identity.identity_inputs (unique_key, insight_tenant_id, "
        "insight_source_id, insight_source_type, source_account_id, value_type, value, "
        f"value_field_name, operation_type, _synced_at, _version) VALUES {rows}",
    )
    yield accounts
    ch.execute(
        instance_cfg,
        "ALTER TABLE identity.identity_inputs DELETE WHERE startsWith(unique_key, "
        "'bindings-probe-') SETTINGS mutations_sync = 2",
    )


@pytest.mark.parametrize("tenant", [FIRST, SECOND])
def test_an_alias_finds_only_the_account_of_its_own_tenant(
    instance_cfg: InstanceConfig, two_tenants_claiming_one_address: dict[str, str], tenant: str
) -> None:
    bindings = Bindings(instance_cfg, client=cast(Any, None), tenant=tenant)

    found = bindings.accounts_claiming(ADDRESS)

    expected = [wire_account("github", SOURCE, two_tenants_claiming_one_address[tenant])]
    assert found == expected, f"tenant {tenant} found {found}"
