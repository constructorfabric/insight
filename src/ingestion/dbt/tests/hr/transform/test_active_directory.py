"""Two tenants with the same Active Directory source, object GUIDs, DNs and emails stay apart from bronze to gold."""

from __future__ import annotations

import pytest
from hr_tenants import SILVER, attribute_values, claims, directory_user, identity_values, people
from two_tenants import OTHER_TENANT, TENANT, TENANTS, TenantLeak, Warehouse, assert_rows_or_leak

USERS = "bronze_active_directory.users"
BUILD = f"tag:active-directory {SILVER}"
EMAIL = "user@example.com"
GUID = "guid-user"


def _user(case: Warehouse, tenant: str, title: str, extracted: str = "2026-01-10T00:00:00", **fields: object) -> None:
    user = {
        "mail": EMAIL,
        "userPrincipalName": EMAIL,
        "displayName": f"User of {title}",
        "jobTitle": title,
        "department": f"{title} department",
        "accountEnabled": True,
        "distinguishedName": "CN=User,DC=example,DC=com",
    }
    directory_user(case, USERS, tenant, GUID, extracted, **{**user, **fields})


def _manager(case: Warehouse, tenant: str, guid: str, mail: str, extracted: str = "2026-01-10T00:00:00") -> None:
    directory_user(
        case,
        USERS,
        tenant,
        guid,
        extracted,
        mail=mail,
        accountEnabled=True,
        distinguishedName="CN=Boss,DC=example,DC=com",
    )


def _parents(case: Warehouse, value_type: str) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT toString(insight_tenant_id) AS insight_tenant_id, source_account_id, value, operation_type"
        " FROM identity.identity_inputs FINAL"
        f" WHERE insight_source_type = 'active-directory' AND value_type = '{value_type}'"
        " ORDER BY insight_tenant_id, _synced_at, value"
    )


def test_each_tenant_reads_only_its_own_directory_user(case: Warehouse) -> None:
    _user(case, OTHER_TENANT, "Analyst")
    _user(case, TENANT, "Engineer", accountEnabled=False)
    case.build(BUILD)

    assert people(case, "active-directory", "source_person_id", "email", "job_title", "department_name", "status") == {
        OTHER_TENANT: [
            {
                "source_person_id": GUID,
                "email": EMAIL,
                "job_title": "Analyst",
                "department_name": "Analyst department",
                "status": "active",
            }
        ],
        TENANT: [
            {
                "source_person_id": GUID,
                "email": EMAIL,
                "job_title": "Engineer",
                "department_name": "Engineer department",
                "status": "terminated",
            }
        ],
    }
    expected = {
        OTHER_TENANT: [{"source_account_id": GUID, "value_label": "Analyst"}],
        TENANT: [{"source_account_id": GUID, "value_label": "Engineer"}],
    }
    assert claims(case, "active-directory", "jobTitle") == expected
    assert attribute_values(case, "active-directory", "jobTitle") == expected
    assert identity_values(case, "active-directory", "display_name") == {
        OTHER_TENANT: [{"source_account_id": GUID, "value": "User of Analyst"}],
        TENANT: [{"source_account_id": GUID, "value": "User of Engineer"}],
    }


def test_a_tenant_still_reaches_silver_with_rows_older_than_another_tenants_watermark(case: Warehouse) -> None:
    _user(case, TENANT, "Engineer", extracted="2026-01-10T00:00:00")
    case.build(BUILD)
    _user(case, OTHER_TENANT, "Analyst", extracted="2026-01-05T00:00:00")
    case.build(BUILD)

    assert people(case, "active-directory", "job_title") == {
        OTHER_TENANT: [{"job_title": "Analyst"}],
        TENANT: [{"job_title": "Engineer"}],
    }
    assert claims(case, "active-directory", "jobTitle") == {
        OTHER_TENANT: [{"source_account_id": GUID, "value_label": "Analyst"}],
        TENANT: [{"source_account_id": GUID, "value_label": "Engineer"}],
    }
    assert identity_values(case, "active-directory", "email") == {
        tenant: [{"source_account_id": GUID, "value": EMAIL}] for tenant in TENANTS
    }


def test_each_tenant_binds_a_report_to_the_manager_its_own_directory_names(case: Warehouse) -> None:
    _manager(case, OTHER_TENANT, "guid-boss-a", "boss-a@example.com")
    _manager(case, TENANT, "guid-boss-b", "boss-b@example.com")
    for tenant in TENANTS:
        _user(case, tenant, "Engineer", managerDn="CN=Boss,DC=example,DC=com")
    case.build(BUILD)

    assert _parents(case, "parent_email") == {
        OTHER_TENANT: [{"source_account_id": GUID, "value": "boss-a@example.com", "operation_type": "UPSERT"}],
        TENANT: [{"source_account_id": GUID, "value": "boss-b@example.com", "operation_type": "UPSERT"}],
    }
    assert _parents(case, "parent_id") == {
        OTHER_TENANT: [{"source_account_id": GUID, "value": "guid-boss-a", "operation_type": "UPSERT"}],
        TENANT: [{"source_account_id": GUID, "value": "guid-boss-b", "operation_type": "UPSERT"}],
    }


def test_a_managers_new_email_reaches_only_the_reports_of_its_own_tenant(case: Warehouse) -> None:
    for tenant in TENANTS:
        _manager(case, tenant, "guid-boss", "boss@example.com")
        _user(case, tenant, "Engineer", managerDn="CN=Boss,DC=example,DC=com")
    case.build(BUILD)
    _manager(case, TENANT, "guid-boss", "boss-renamed@example.com", extracted="2026-01-11T00:00:00")
    case.build(BUILD)

    parents = _parents(case, "parent_email")

    assert [row["value"] for row in parents[OTHER_TENANT]] == ["boss@example.com"], parents
    assert [row["value"] for row in parents[TENANT]] == ["boss@example.com", "boss-renamed@example.com"], parents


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
    case.build("active_directory__users_snapshot")
    case.track_earlier("active_directory__users_snapshot", OTHER_TENANT)
    case.build(BUILD, full_refresh=full_refresh)

    assert_rows_or_leak(
        identity_values(case, "active-directory", "display_name"),
        {
            OTHER_TENANT: [{"source_account_id": GUID, "value": "User of Analyst"}],
            TENANT: [{"source_account_id": GUID, "value": "User of Engineer"}],
        },
        OTHER_TENANT,
    )
