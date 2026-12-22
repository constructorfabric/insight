"""The rows of a removed connector instance leave silver and gold, and stay in staging."""

from __future__ import annotations

import json

import pytest
from hr_tenants import SILVER, attribute_values, employee, identity_values, people
from two_tenants import OTHER_TENANT, SOURCE, TENANT, Warehouse

ABSENCES = "class_person_absences"
EMPLOYEE = "7"
STAGING = "SELECT count() AS rows FROM staging.bamboohr__identity_inputs WHERE toString(insight_tenant_id) = "


def _set_removed(case: Warehouse, removed: bool, version: int) -> None:
    case.client.command(
        "INSERT INTO ingestion_history.connector_removals"
        " VALUES ({tenant:String}, 'bamboohr', {source:String}, {removed:Bool}, now64(3), NULL, {version:UInt64})",
        parameters={"tenant": TENANT, "source": SOURCE, "removed": removed, "version": version},
    )


def _served(case: Warehouse) -> dict[str, dict[str, list[dict[str, object]]]]:
    return {
        "people": people(case, "bamboohr", "source_person_id"),
        "attributes": attribute_values(case, "bamboohr", "jobTitle"),
        "identity": identity_values(case, "bamboohr", "email"),
        "absences": case.by_tenant("SELECT insight_tenant_id, account_id FROM silver.class_person_absences FINAL"),
    }


@pytest.fixture
def loaded(case: Warehouse) -> Warehouse:
    for tenant in (OTHER_TENANT, TENANT):
        employee(case, tenant, EMPLOYEE, workEmail="user@example.com", displayName="Example", jobTitle="Engineer")
        case.insert(
            "bronze_bamboohr.whos_out",
            tenant,
            {
                "unique_key": tenant,
                "entries_json": json.dumps(
                    [{"type": "timeOff", "employeeId": EMPLOYEE, "start": "2026-01-05", "end": "2026-01-06"}]
                ),
                "window_start": "2026-01-01",
                "window_end": "2026-01-31",
            },
        )
    case.build(f"tag:bamboohr {SILVER} {ABSENCES}")
    return case


def test_the_rebuild_after_a_removal_hides_only_the_removed_instance(loaded: Warehouse) -> None:
    before = _served(loaded)
    assert all(rows for served in before.values() for rows in served.values()), before
    staged = loaded.rows(f"{STAGING}'{TENANT}'")

    _set_removed(loaded, True, version=1)
    loaded.build(f"{SILVER} {ABSENCES}", full_refresh=True)

    assert _served(loaded) == {name: {**served, TENANT: []} for name, served in before.items()}
    assert loaded.rows(f"{STAGING}'{TENANT}'") == staged


def test_an_instance_that_is_configured_again_counts_again_at_its_next_build(loaded: Warehouse) -> None:
    before = _served(loaded)
    _set_removed(loaded, True, version=1)
    loaded.build(f"{SILVER} {ABSENCES}", full_refresh=True)

    _set_removed(loaded, False, version=2)
    loaded.build(f"tag:bamboohr {SILVER} {ABSENCES}")

    assert _served(loaded) == before
