"""A Bitbucket account without a tenant fails the identity-inputs build instead of losing its tenant."""

from __future__ import annotations

import pytest
from conftest import SOURCE, TENANT, Warehouse

MODEL = "bitbucket_cloud__identity_inputs"
GUARD_MESSAGE = f"staging.{MODEL}: a Bronze insight_tenant_id is NULL, empty or not a UUID"
UUID_CAST_ERROR = "CANNOT_PARSE_UUID"
WARN = ("--vars", "{bronze_tenant_on_invalid: warn}")
BRONZE = "bronze_bitbucket_cloud"
ACCOUNT = "{example-account}"

# Every bronze table the model reads a tenant from, with the column that names the account.
ACCOUNT_SOURCES = (
    ("pull_requests", {"author_account_id": ACCOUNT}),
    ("pull_request_activity", {"actor_account_id": ACCOUNT}),
    ("pull_request_commits", {"author_account_id": ACCOUNT}),
    ("workspace_members", {"account_id": ACCOUNT, "display_name": "Example User"}),
)


def _seed(case: Warehouse, table: str, columns: dict[str, object], tenant: str | None) -> None:
    row = {"unique_key": f"{SOURCE}-{table}-1", **columns}
    case.insert(table, tenant, row, "2026-01-10T00:00:00", database=BRONZE)


@pytest.mark.parametrize(("table", "columns"), ACCOUNT_SOURCES, ids=[table for table, _ in ACCOUNT_SOURCES])
def test_a_tenanted_account_reaches_staging(case: Warehouse, table: str, columns: dict[str, object]) -> None:
    _seed(case, table, columns, TENANT)
    case.build(f"+{MODEL}", full_refresh=True)

    tenants = case.rows(f"SELECT DISTINCT toString(insight_tenant_id) AS tenant FROM staging.{MODEL}")

    assert tenants == [{"tenant": TENANT}], f"{table}: {tenants}"


@pytest.mark.parametrize(("table", "columns"), ACCOUNT_SOURCES, ids=[table for table, _ in ACCOUNT_SOURCES])
def test_an_account_without_a_tenant_fails_the_build(case: Warehouse, table: str, columns: dict[str, object]) -> None:
    _seed(case, table, columns, None)

    success, log = case.build_status(f"+{MODEL}", full_refresh=True)

    assert not success, f"{MODEL} should refuse a {table} row without a tenant"
    assert GUARD_MESSAGE in log, log


def test_warn_mode_still_refuses_an_account_without_a_tenant(case: Warehouse) -> None:
    # tenant_uuid() casts the '' that warn mode keeps: no row may resolve under a tenant nobody signs in to.
    table, columns = ACCOUNT_SOURCES[-1]
    _seed(case, table, columns, None)

    success, log = case.build_status(f"+{MODEL}", *WARN, full_refresh=True)

    assert not success, f"{MODEL} should refuse a {table} row without a tenant in warn mode too"
    assert UUID_CAST_ERROR in log, log
