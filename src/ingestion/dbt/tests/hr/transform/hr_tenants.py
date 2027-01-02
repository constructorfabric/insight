"""Bronze writers and readers the HR-directory two-tenant suites share."""

from __future__ import annotations

import json

from two_tenants import SOURCE, Warehouse

SILVER = "class_people class_person_attribute_claims identity_inputs account_attribute_values"


def key(tenant: str | None, native_id: str) -> str:
    return f"{tenant}-{SOURCE}-{native_id}"


def directory_user(
    case: Warehouse, table: str, tenant: str, guid: str, extracted: str = "2026-01-10T00:00:00", **fields: object
) -> None:
    """One Active Directory or Entra user, keyed the way both connectors key it."""
    case.insert(table, tenant, {"unique_key": key(tenant, guid), "id": guid, **fields}, extracted)


def employee(
    case: Warehouse, tenant: str, employee_id: str, extracted: str = "2026-01-10T00:00:00", **fields: object
) -> None:
    """One BambooHR employee whose `raw_data` carries the same fields, as the connector emits it."""
    record = {"id": employee_id, "status": "Active", **fields}
    case.insert(
        "bronze_bamboohr.employees",
        tenant,
        {"unique_key": key(tenant, employee_id), **record, "raw_data": json.dumps(record, sort_keys=True)},
        extracted,
    )


def people(case: Warehouse, source: str, *columns: str) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        f"SELECT insight_tenant_id, {', '.join(columns)} FROM silver.class_people FINAL"
        f" WHERE source = '{source}' AND insight_source_id = '{SOURCE}' ORDER BY insight_tenant_id, source_person_id"
    )


def claims(case: Warehouse, source_type: str, field: str) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT insight_tenant_id, source_account_id, value_label FROM silver.class_person_attribute_claims FINAL"
        f" WHERE insight_source_type = '{source_type}' AND field_id = '{field}' AND claim_action = 'set'"
        " ORDER BY insight_tenant_id, source_account_id, observed_at"
    )


def attribute_values(case: Warehouse, source_type: str, field: str) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT toString(insight_tenant_id) AS insight_tenant_id, source_account_id, value_label"
        " FROM insight.account_attribute_values"
        f" WHERE insight_source_type = '{source_type}' AND field_id = '{field}' AND valid_to IS NULL"
        " ORDER BY insight_tenant_id, source_account_id"
    )


def identity_values(
    case: Warehouse, source_type: str, value_type: str, relation: str = "identity.identity_inputs"
) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT DISTINCT toString(insight_tenant_id) AS insight_tenant_id, source_account_id, value"
        f" FROM {relation} FINAL"
        f" WHERE insight_source_type = '{source_type}' AND value_type = '{value_type}' AND operation_type = 'UPSERT'"
        " ORDER BY insight_tenant_id, source_account_id, value"
    )
