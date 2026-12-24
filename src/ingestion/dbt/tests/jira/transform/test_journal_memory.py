"""The journal builds within a memory budget on a server with no join statistics.

The stages and the journal statement have many joins each. Without size
statistics from an earlier run, `parallel_hash` takes a hash table per thread
for each join, whatever the inputs hold. The post-hook drops the stages, so the
test writes them again from the statements the build logged, under the budget,
and then runs the compiled journal statement under the same budget.
"""

from __future__ import annotations

import json

from conftest import DBT_DIR, Scenario
from helpers import SOURCE_ID, event, field, issue, item

LABELS = "labels"
COMPONENTS = "components"
STAGES = ("scope", "batch", "kinds", "ranked_events", "ordered_events", "element_wise_state")
STAGE_DDL = rf"(?i)(CREATE TABLE|INSERT INTO) `staging`\.`jira__field_history_derived__({'|'.join(STAGES)})`"
COLD = {"collect_hash_table_stats_during_joins": 0, "max_threads": 8}
BUDGET = {"max_memory_usage": 100_000_000}


def _seed(scenario: Scenario) -> None:
    scenario.seed(
        fields=[
            field(LABELS, name="Labels", schema_type="array", schema_items="string"),
            field(COMPONENTS, name="Components", schema_type="array", schema_items="component"),
        ],
        issues=[
            issue("TST-1", jira_id="1001", fields={LABELS: ["a", "b"]}),
            issue("TST-2", jira_id="1002", fields={COMPONENTS: [{"id": "11", "name": "ui"}]}),
        ],
        events=[
            event("TST-1", 101, "2026-01-06T10:00:00", [item(LABELS, frm_str="a", to_str="a b")], jira_id="1001"),
            event(
                "TST-2",
                201,
                "2026-01-07T10:00:00",
                [item(COMPONENTS, frm="10", frm_str="core", to="11", to_str="ui")],
                jira_id="1002",
            ),
        ],
    )


def _stage_statements(scenario: Scenario, since: str) -> list[str]:
    """The CREATE and INSERT statements of the stages since `since`, in the order they ran."""
    scenario.warehouse.execute("SYSTEM FLUSH LOGS")
    rows = scenario.warehouse.rows(
        "SELECT query FROM system.query_log"
        " WHERE type = 'QueryFinish' AND query_kind IN ('Create', 'Insert')"
        "   AND event_time_microseconds >= parseDateTime64BestEffort({since:String}, 6)"
        "   AND match(query, {stage:String})"
        " ORDER BY event_time_microseconds",
        {"since": since, "stage": STAGE_DDL},
    )
    return [r["query"] for r in rows]


def test_the_journal_builds_within_a_memory_budget_on_many_threads(scenario: Scenario) -> None:
    _seed(scenario)
    since = scenario.warehouse.rows("SELECT toString(now64(6)) AS now")[0]["now"]
    scenario.build()
    statements = _stage_statements(scenario, since)
    assert len(statements) == 2 * len(STAGES), statements

    scenario.warehouse.dbt("compile", "--select", "jira__field_history_derived")
    model = json.loads((DBT_DIR / "target/manifest.json").read_text())["nodes"][
        "model.ingestion.jira__field_history_derived"
    ]
    settings = model["config"]["query_settings"]
    assert settings["join_algorithm"] == "hash"

    with scenario.warehouse.client() as client:
        try:
            for statement in statements:
                client.command(statement, settings=COLD | BUDGET)
            rebuilt = client.query(model["compiled_code"], settings=settings | COLD | BUDGET).named_results()
            keys = sorted(r["unique_key"] for r in rebuilt if r["insight_source_id"] == SOURCE_ID)
        finally:
            for stage in STAGES:
                client.command(f"DROP TABLE IF EXISTS staging.jira__field_history_derived__{stage}")
    built = scenario.warehouse.rows(
        "SELECT unique_key FROM staging.jira__field_history_derived FINAL WHERE insight_source_id = {source:String}",
        {"source": SOURCE_ID},
    )

    assert keys, "the scenario built no journal row"
    assert keys == sorted(r["unique_key"] for r in built)
