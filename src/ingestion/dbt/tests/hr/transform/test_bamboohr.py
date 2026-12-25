"""Two tenants with the same BambooHR source, employee ids, leave ids and emails stay apart from bronze to gold."""

from __future__ import annotations

import json

import pytest
from hr_tenants import SILVER, attribute_values, claims, employee, identity_values, key, people
from two_tenants import OTHER_TENANT, SOURCE, TENANT, TENANTS, Warehouse, assert_rows_or_leak

PEOPLE = f"tag:bamboohr {SILVER} class_hr_working_hours"
LEAVE = "bamboohr__hr_events class_hr_events"
ABSENCES = "bamboohr__person_absences class_person_absences"
COHORTS = f"{PEOPLE} account_assignment person_map metric_entity_cohorts_current"
EMPLOYEE = "7"
EMAIL = "employee@example.com"
PERSON = "33333333-3333-4333-8333-333333333333"


def _employee(
    case: Warehouse, tenant: str, title: str, extracted: str = "2026-01-10T00:00:00", **fields: object
) -> None:
    employee(
        case,
        tenant,
        EMPLOYEE,
        extracted,
        **{
            "workEmail": EMAIL,
            "displayName": f"Employee of {title}",
            "jobTitle": title,
            "department": f"{title} department",
            **fields,
        },
    )


def _leave(case: Warehouse, tenant: str, hours: str, extracted: str = "2026-01-10T00:00:00") -> None:
    case.insert(
        "bronze_bamboohr.leave_requests",
        tenant,
        {
            "unique_key": key(tenant, "leave-1"),
            "id": "leave-1",
            "employeeId": EMPLOYEE,
            "type": json.dumps({"name": "Vacation"}),
            "start": "2026-01-02",
            "end": "2026-01-03",
            "amount": json.dumps({"amount": hours, "unit": "hours"}),
            "status": json.dumps({"status": "approved"}),
            "created": "2026-01-01",
        },
        extracted,
    )


def _whos_out(case: Warehouse, tenant: str, entries: list[dict[str, object]], extracted: str) -> None:
    case.insert(
        "bronze_bamboohr.whos_out",
        tenant,
        {
            "unique_key": json.dumps([tenant, SOURCE], separators=(",", ":")),
            "entries_json": json.dumps(entries),
            "window_start": "2026-01-01",
            "window_end": "2026-01-31",
        },
        extracted,
    )


def _time_off(start: str, end: str) -> dict[str, object]:
    return {"type": "timeOff", "employeeId": EMPLOYEE, "start": start, "end": end}


def _events(case: Warehouse) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT insight_tenant_id, source_person_id, email, duration_amount FROM silver.class_hr_events FINAL"
        " ORDER BY insight_tenant_id"
    )


def _absences(case: Warehouse) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT insight_tenant_id, account_id, toString(start_date) AS start_date, toString(end_date) AS end_date"
        " FROM silver.class_person_absences FINAL ORDER BY insight_tenant_id, start_date"
    )


def _deletes(case: Warehouse, value_type: str) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT DISTINCT toString(insight_tenant_id) AS insight_tenant_id, source_account_id, value"
        " FROM identity.identity_inputs FINAL"
        f" WHERE insight_source_type = 'bamboohr' AND value_type = '{value_type}' AND operation_type = 'DELETE'"
        " ORDER BY insight_tenant_id, source_account_id"
    )


def _bind_person(case: Warehouse, tenant: str) -> None:
    case.client.command(
        "INSERT INTO identity.identity_persons"
        " (id, value_type, insight_source_type, insight_source_id, insight_tenant_id, value_effective,"
        " person_id, author_person_id, created_at, _synced_at)"
        f" SELECT 1, 'id', 'bamboohr', toUUID(UUIDNumToString(sipHash128('{SOURCE}'))), '{tenant}', '{EMPLOYEE}',"
        f" '{PERSON}', '{PERSON}', now64(6), now64(3)"
    )


def test_each_tenant_reads_only_its_own_employee(case: Warehouse) -> None:
    _employee(case, OTHER_TENANT, "Analyst")
    _employee(case, TENANT, "Engineer", status="Inactive", employmentHistoryStatus="Terminated")
    case.build(PEOPLE)

    assert people(case, "bamboohr", "source_person_id", "email", "job_title", "department_name", "status") == {
        OTHER_TENANT: [
            {
                "source_person_id": EMPLOYEE,
                "email": EMAIL,
                "job_title": "Analyst",
                "department_name": "Analyst department",
                "status": "active",
            }
        ],
        TENANT: [
            {
                "source_person_id": EMPLOYEE,
                "email": EMAIL,
                "job_title": "Engineer",
                "department_name": "Engineer department",
                "status": "terminated",
            }
        ],
    }
    working_hours = case.by_tenant(
        "SELECT insight_tenant_id, source_person_id, display_name FROM silver.class_hr_working_hours FINAL"
    )
    assert working_hours == {
        OTHER_TENANT: [{"source_person_id": EMPLOYEE, "display_name": "Employee of Analyst"}],
        TENANT: [],
    }, working_hours
    expected = {
        OTHER_TENANT: [{"source_account_id": EMPLOYEE, "value_label": "Analyst"}],
        TENANT: [{"source_account_id": EMPLOYEE, "value_label": "Engineer"}],
    }
    assert claims(case, "bamboohr", "jobTitle") == expected
    assert attribute_values(case, "bamboohr", "jobTitle") == expected
    assert identity_values(case, "bamboohr", "person_job_title") == {
        OTHER_TENANT: [{"source_account_id": EMPLOYEE, "value": "Analyst"}],
        TENANT: [{"source_account_id": EMPLOYEE, "value": "Engineer"}],
    }
    assert identity_values(case, "bamboohr", "roster_membership") == {
        OTHER_TENANT: [{"source_account_id": EMPLOYEE, "value": "active"}],
        TENANT: [],
    }


def test_a_terminated_employee_leaves_the_roster(case: Warehouse) -> None:
    _employee(case, OTHER_TENANT, "Analyst")
    _employee(case, TENANT, "Engineer")
    case.build(PEOPLE)
    _employee(case, TENANT, "Engineer", extracted="2026-01-11T00:00:00", status="Terminated")
    case.build(PEOPLE)

    deleted = {OTHER_TENANT: [], TENANT: [{"source_account_id": EMPLOYEE, "value": ""}]}
    assert _deletes(case, "roster_membership") == deleted
    assert _deletes(case, "email") == deleted
    assert _deletes(case, "id") == deleted


def test_a_cleared_job_title_deletes_only_the_person_profile_claim(case: Warehouse) -> None:
    _employee(case, OTHER_TENANT, "Analyst")
    _employee(case, TENANT, "Engineer")
    case.build(PEOPLE)
    _employee(case, TENANT, "Engineer", extracted="2026-01-11T00:00:00", jobTitle="")
    case.build(PEOPLE)

    assert _deletes(case, "person_job_title") == {
        OTHER_TENANT: [],
        TENANT: [{"source_account_id": EMPLOYEE, "value": ""}],
    }
    assert _deletes(case, "job_title") == {tenant: [] for tenant in TENANTS}
    assert _deletes(case, "roster_membership") == {tenant: [] for tenant in TENANTS}


def test_each_tenant_attaches_a_leave_to_its_own_employee(case: Warehouse) -> None:
    _employee(case, OTHER_TENANT, "Analyst", workEmail="analyst@example.com")
    _employee(case, TENANT, "Engineer", workEmail="engineer@example.com")
    _leave(case, OTHER_TENANT, "8")
    _leave(case, TENANT, "16")
    case.build(LEAVE)

    assert _events(case) == {
        OTHER_TENANT: [{"source_person_id": EMPLOYEE, "email": "analyst@example.com", "duration_amount": 8.0}],
        TENANT: [{"source_person_id": EMPLOYEE, "email": "engineer@example.com", "duration_amount": 16.0}],
    }


def test_a_leave_does_not_borrow_the_email_of_another_tenants_employee(case: Warehouse) -> None:
    _employee(case, TENANT, "Engineer")
    for tenant in TENANTS:
        _leave(case, tenant, "8")
    case.build(LEAVE)

    assert _events(case) == {
        OTHER_TENANT: [{"source_person_id": EMPLOYEE, "email": None, "duration_amount": 8.0}],
        TENANT: [{"source_person_id": EMPLOYEE, "email": EMAIL, "duration_amount": 8.0}],
    }


def test_each_tenant_reads_only_its_own_latest_absence_snapshot(case: Warehouse) -> None:
    _whos_out(case, OTHER_TENANT, [_time_off("2026-01-05", "2026-01-06")], "2026-01-01T00:00:00")
    _whos_out(case, TENANT, [_time_off("2026-01-12", "2026-01-14")], "2026-01-10T00:00:00")
    case.build(ABSENCES)

    assert _absences(case) == {
        OTHER_TENANT: [{"account_id": EMPLOYEE, "start_date": "2026-01-05", "end_date": "2026-01-06"}],
        TENANT: [{"account_id": EMPLOYEE, "start_date": "2026-01-12", "end_date": "2026-01-14"}],
    }

    _whos_out(case, TENANT, [], "2026-01-11T00:00:00")
    case.build(ABSENCES)

    assert _absences(case) == {
        OTHER_TENANT: [{"account_id": EMPLOYEE, "start_date": "2026-01-05", "end_date": "2026-01-06"}],
        TENANT: [],
    }


def test_a_tenant_still_reaches_silver_with_rows_older_than_another_tenants_watermark(case: Warehouse) -> None:
    _employee(case, TENANT, "Engineer", extracted="2026-01-10T00:00:00")
    _leave(case, TENANT, "16", extracted="2026-01-10T00:00:00")
    case.build(f"{PEOPLE} {LEAVE}")
    _employee(case, OTHER_TENANT, "Analyst", extracted="2026-01-05T00:00:00")
    _leave(case, OTHER_TENANT, "8", extracted="2026-01-05T00:00:00")
    case.build(f"{PEOPLE} {LEAVE}")

    assert people(case, "bamboohr", "job_title") == {
        OTHER_TENANT: [{"job_title": "Analyst"}],
        TENANT: [{"job_title": "Engineer"}],
    }
    assert claims(case, "bamboohr", "jobTitle") == {
        OTHER_TENANT: [{"source_account_id": EMPLOYEE, "value_label": "Analyst"}],
        TENANT: [{"source_account_id": EMPLOYEE, "value_label": "Engineer"}],
    }
    assert identity_values(case, "bamboohr", "email") == {
        tenant: [{"source_account_id": EMPLOYEE, "value": EMAIL}] for tenant in TENANTS
    }
    assert _events(case) == {
        OTHER_TENANT: [{"source_person_id": EMPLOYEE, "email": EMAIL, "duration_amount": 8.0}],
        TENANT: [{"source_person_id": EMPLOYEE, "email": EMAIL, "duration_amount": 16.0}],
    }


def test_one_person_in_two_tenants_joins_the_org_cohort_of_each_tenant(case: Warehouse) -> None:
    _employee(case, OTHER_TENANT, "Analyst")
    _employee(case, TENANT, "Engineer")
    case.build(COHORTS)
    for tenant in TENANTS:
        _bind_person(case, tenant)

    cohorts = case.by_tenant(
        "SELECT toString(insight_tenant_id) AS insight_tenant_id, entity_id, cohort_id"
        " FROM insight.metric_entity_cohorts_current ORDER BY insight_tenant_id"
    )

    assert cohorts == {
        OTHER_TENANT: [{"entity_id": PERSON, "cohort_id": "Analyst department"}],
        TENANT: [{"entity_id": PERSON, "cohort_id": "Engineer department"}],
    }, cohorts


@pytest.mark.parametrize("full_refresh", [pytest.param(False, id="incremental"), pytest.param(True, id="full-refresh")])
def test_identity_inputs_tracked_before_another_tenants_watermark_still_arrive(
    case: Warehouse, full_refresh: bool
) -> None:
    _employee(case, TENANT, "Engineer")
    case.build(PEOPLE)
    _employee(case, OTHER_TENANT, "Analyst")
    case.build("bamboohr__employees_snapshot")
    case.track_earlier("bamboohr__employees_snapshot", OTHER_TENANT)
    case.build(PEOPLE, full_refresh=full_refresh)

    assert_rows_or_leak(
        identity_values(case, "bamboohr", "person_job_title"),
        {
            OTHER_TENANT: [{"source_account_id": EMPLOYEE, "value": "Analyst"}],
            TENANT: [{"source_account_id": EMPLOYEE, "value": "Engineer"}],
        },
        OTHER_TENANT,
    )
