"""Two tenants with the same Entra source, object ids and emails stay apart from bronze to gold."""

from __future__ import annotations

import pytest
from hr_tenants import SILVER, attribute_values, claims, directory_user, identity_values, people
from two_tenants import OTHER_TENANT, TENANT, TENANTS, TenantLeak, Warehouse, assert_rows_or_leak

BUILD = f"tag:ms-entra {SILVER}"
EMAIL = "user@example.com"
GUID = "object-user"


def _user(case: Warehouse, tenant: str, title: str, extracted: str = "2026-01-10T00:00:00", **fields: object) -> None:
    user = {
        "mail": EMAIL,
        "userPrincipalName": EMAIL,
        "displayName": f"User of {title}",
        "jobTitle": title,
        "department": f"{title} department",
        "accountEnabled": True,
        "userType": "Member",
    }
    directory_user(case, "bronze_ms_entra.users", tenant, GUID, extracted, **{**user, **fields})


def _deletes(case: Warehouse) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT DISTINCT toString(insight_tenant_id) AS insight_tenant_id, value_type"
        " FROM identity.identity_inputs FINAL"
        " WHERE insight_source_type = 'ms-entra' AND operation_type = 'DELETE'"
        " ORDER BY insight_tenant_id, value_type"
    )


def test_each_tenant_reads_only_its_own_directory_user(case: Warehouse) -> None:
    _user(case, OTHER_TENANT, "Analyst", userType="Guest")
    _user(case, TENANT, "Engineer")
    case.build(BUILD)

    assert people(case, "ms-entra", "source_person_id", "email", "job_title", "department_name") == {
        OTHER_TENANT: [
            {"source_person_id": GUID, "email": EMAIL, "job_title": "Analyst", "department_name": "Analyst department"}
        ],
        TENANT: [
            {
                "source_person_id": GUID,
                "email": EMAIL,
                "job_title": "Engineer",
                "department_name": "Engineer department",
            }
        ],
    }
    assert claims(case, "ms-entra", "userType") == {
        OTHER_TENANT: [{"source_account_id": GUID, "value_label": "Guest"}],
        TENANT: [{"source_account_id": GUID, "value_label": "Member"}],
    }
    assert attribute_values(case, "ms-entra", "jobTitle") == {
        OTHER_TENANT: [{"source_account_id": GUID, "value_label": "Analyst"}],
        TENANT: [{"source_account_id": GUID, "value_label": "Engineer"}],
    }
    assert identity_values(case, "ms-entra", "display_name") == {
        OTHER_TENANT: [{"source_account_id": GUID, "value": "User of Analyst"}],
        TENANT: [{"source_account_id": GUID, "value": "User of Engineer"}],
    }


def test_a_disabled_account_deletes_identity_only_in_its_own_tenant(case: Warehouse) -> None:
    for tenant in TENANTS:
        _user(case, tenant, "Engineer")
    case.build(BUILD)
    _user(case, TENANT, "Engineer", extracted="2026-01-11T00:00:00", accountEnabled=False)
    case.build(BUILD)

    deletes = _deletes(case)

    assert deletes[OTHER_TENANT] == [], deletes
    assert {row["value_type"] for row in deletes[TENANT]} == {
        "display_name",
        "email",
        "employee_id",
        "id",
        "sam_account",
    }, deletes
    assert people(case, "ms-entra", "status") == {
        OTHER_TENANT: [{"status": "active"}],
        TENANT: [{"status": "terminated"}],
    }


def test_a_tenant_still_reaches_silver_with_rows_older_than_another_tenants_watermark(case: Warehouse) -> None:
    _user(case, TENANT, "Engineer", extracted="2026-01-10T00:00:00")
    case.build(BUILD)
    _user(case, OTHER_TENANT, "Analyst", extracted="2026-01-05T00:00:00")
    case.build(BUILD)

    assert people(case, "ms-entra", "job_title") == {
        OTHER_TENANT: [{"job_title": "Analyst"}],
        TENANT: [{"job_title": "Engineer"}],
    }
    assert claims(case, "ms-entra", "jobTitle") == {
        OTHER_TENANT: [{"source_account_id": GUID, "value_label": "Analyst"}],
        TENANT: [{"source_account_id": GUID, "value_label": "Engineer"}],
    }
    assert identity_values(case, "ms-entra", "email") == {
        tenant: [{"source_account_id": GUID, "value": EMAIL}] for tenant in TENANTS
    }


@pytest.mark.parametrize(
    "full_refresh",
    [
        pytest.param(
            False,
            marks=pytest.mark.xfail(
                strict=True,
                raises=TenantLeak,
                reason="tenant leak #4486: identity_inputs_from_history keeps one watermark per table",
            ),
            id="incremental",
        ),
        pytest.param(True, id="full-refresh"),
    ],
)
def test_identity_inputs_tracked_before_another_tenants_watermark_still_arrive(
    case: Warehouse, full_refresh: bool
) -> None:
    _user(case, TENANT, "Engineer")
    case.build(BUILD)
    _user(case, OTHER_TENANT, "Analyst")
    case.build("ms_entra__users_snapshot")
    case.track_earlier("ms_entra__users_snapshot", OTHER_TENANT)
    case.build(BUILD, full_refresh=full_refresh)

    assert_rows_or_leak(
        identity_values(case, "ms-entra", "display_name"),
        {
            OTHER_TENANT: [{"source_account_id": GUID, "value": "User of Analyst"}],
            TENANT: [{"source_account_id": GUID, "value": "User of Engineer"}],
        },
        OTHER_TENANT,
    )
