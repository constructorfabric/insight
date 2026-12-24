"""A board field's change log records its real name, from the first version on."""

from __future__ import annotations

from conftest import SOURCE, TENANT, Warehouse

FIELD = "PVTSSF_example"


def _field_version(case: Warehouse, name: str, extracted: str) -> None:
    case.insert(
        "project_fields",
        TENANT,
        {
            "unique_key": f"{TENANT}-{SOURCE}-{FIELD}",
            "field_id": FIELD,
            "field_name": name,
            "data_type": "SINGLE_SELECT",
        },
        extracted,
    )
    case.build("+github__project_fields_history")


def test_a_renamed_field_records_its_first_name_and_the_rename(case: Warehouse) -> None:
    case.client.command("DROP TABLE IF EXISTS staging.github__project_fields_snapshot")
    _field_version(case, "Status", "2026-01-01T00:00:00")
    case.client.command("TRUNCATE TABLE bronze_github.project_fields")
    _field_version(case, "Stage", "2026-01-02T00:00:00")

    changes = case.rows(
        "SELECT old_value, new_value FROM staging.github__project_fields_history"
        f" WHERE entity_id = '{FIELD}' AND field_name = 'field_name' ORDER BY updated_at"
    )

    assert [(r["old_value"], r["new_value"]) for r in changes] == [("", "Status"), ("Status", "Stage")]
