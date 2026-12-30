"""Memory budgets of the YouTrack models that a cold server or a long Bronze history makes large."""

import json

import pytest
from conftest import DBT, SOURCE, TENANT, Warehouse
from test_status_entries import FIRST_USER, MERGED, OPEN, PROGRESS, bind_roles, state_change, state_field, status_values

COLD = {"collect_hash_table_stats_during_joins": 0, "max_threads": 8}
BUDGET_BYTES = 50_000_000
SNAPSHOTS = 5_000
VALUES = 40


def compiled(case: Warehouse, model: str) -> tuple[str, dict[str, object]]:
    case.dbt("compile", "--select", model)
    manifest = json.loads((DBT / "target/manifest.json").read_text())
    node = manifest["nodes"][f"model.ingestion.{model}"]
    return node["compiled_code"], node["config"]["query_settings"]


def status_history(case: Warehouse) -> None:
    bind_roles(case, "field-state")
    status_values(case, "field-state")
    case.issue(FIRST_USER, "SingleUserIssueCustomField", extra_fields=[state_field("field-state", MERGED)])
    state_change(case, "to-progress", OPEN, PROGRESS, day=0)
    state_change(case, "to-merged", PROGRESS, MERGED, day=1)
    case.build()


@pytest.mark.parametrize(
    ("model", "key"), [("youtrack__task_statuses", "unique_key"), ("youtrack__activities", "event_id")]
)
def test_model_builds_within_a_memory_budget_on_many_threads(case: Warehouse, model: str, key: str) -> None:
    """Without size statistics from an earlier run, `parallel_hash` takes a hash table per thread for each join."""
    status_history(case)
    sql, settings = compiled(case, model)
    assert settings["join_algorithm"] == "hash"

    budget = settings | COLD | {"max_memory_usage": BUDGET_BYTES}
    rebuilt = sorted(r[key] for r in case.client.query(sql, settings=budget).named_results())
    built = sorted(r[key] for r in case.rows(f"SELECT {key} FROM staging.{model}"))

    assert rebuilt, f"the scenario built no row of {model}"
    assert rebuilt == built


def test_the_latest_snapshot_of_each_value_is_read_within_a_memory_budget(case: Warehouse) -> None:
    """Every sync stores every value of every bundle again, so a value has as many Bronze rows as syncs."""
    case.client.command(f"""INSERT INTO bronze_youtrack.youtrack_field_values
        (_airbyte_raw_id, _airbyte_extracted_at, _airbyte_meta, _airbyte_generation_id, project_id, field_id,
         field_type_id, bundle_id, insight_tenant_id, insight_source_id, unique_key, bundle_json, values_json)
        SELECT generateUUIDv4(), toDateTime64('2026-01-01 00:00:00', 3) + toIntervalMinute(intDiv(number, {VALUES})),
            '{{}}', 0, 'project-1', 'field-type', 'enum[1]', 'bundle-type', '{TENANT}', '{SOURCE}',
            concat('synthetic-', toString(number)), '{{}}',
            toJSONString(concat('{{"collection":"values","value":{{"id":"type-', toString(number % {VALUES}),
                '","name":"Type ', toString(number % {VALUES}), ' sync ', toString(intDiv(number, {VALUES})),
                '","description":"', repeat('x', 200), '"}}}}'))
        FROM numbers({SNAPSHOTS * VALUES})""")
    case.build("youtrack__bundle_values")

    budget = COLD | {"max_memory_usage": BUDGET_BYTES}
    rows = case.client.query(
        "SELECT value_id, value_name FROM staging.youtrack__bundle_values ORDER BY value_id", settings=budget
    ).result_rows

    last = SNAPSHOTS - 1
    assert sorted(rows) == sorted((f"type-{v}", f"Type {v} sync {last}") for v in range(VALUES))
