"""The rows of a removed connector instance leave silver and gold, and stay in staging."""

from __future__ import annotations

import json

import pytest
from hr_tenants import SILVER, attribute_values, claims, directory_user, employee, identity_values, people
from two_tenants import OTHER_TENANT, TENANT, Warehouse

ABSENCES = "class_person_absences"
EMPLOYEE = "7"
STAGING = "SELECT count() AS rows FROM staging.bamboohr__identity_inputs WHERE toString(insight_tenant_id) = "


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

    loaded.set_removed("bamboohr", True, version=1)
    loaded.build(f"{SILVER} {ABSENCES}", full_refresh=True)

    assert _served(loaded) == {name: {**served, TENANT: []} for name, served in before.items()}
    assert loaded.rows(f"{STAGING}'{TENANT}'") == staged


def test_an_instance_that_is_configured_again_counts_again_at_its_next_build(loaded: Warehouse) -> None:
    before = _served(loaded)
    loaded.set_removed("bamboohr", True, version=1)
    loaded.build(f"{SILVER} {ABSENCES}", full_refresh=True)

    loaded.set_removed("bamboohr", False, version=2)
    loaded.build(f"tag:bamboohr {SILVER} {ABSENCES}")

    assert _served(loaded) == before


def test_the_newer_claims_of_another_directory_with_the_same_source_id_hide_no_claim_that_comes_back(
    case: Warehouse,
) -> None:
    claims_class = "class_person_attribute_claims"
    employee(case, TENANT, EMPLOYEE, workEmail="user@example.com", jobTitle="Engineer")
    case.build(f"+{claims_class}")
    directory_user(case, "bronze_ms_entra.users", TENANT, "example-guid", jobTitle="Engineer")
    case.build(f"+{claims_class}")
    before = claims(case, "bamboohr", "jobTitle")
    assert before[TENANT] and claims(case, "ms-entra", "jobTitle")[TENANT]

    case.set_removed("bamboohr", True, version=1)
    case.build(claims_class, full_refresh=True)
    assert claims(case, "bamboohr", "jobTitle")[TENANT] == []

    case.set_removed("bamboohr", False, version=2)
    case.build(claims_class)

    assert claims(case, "bamboohr", "jobTitle") == before
