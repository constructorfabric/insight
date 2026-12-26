"""The class table admits a producer's rows whatever another producer stamped.

`silver.class_task_field_history` is written by several producers, each
stamping `_version` on its own clock: the Jira journal by bronze extraction
time, the availability and lifecycle arms by build time, other trackers by
their own rules. An incremental run admits rows above a boundary, and a
boundary taken over the whole table lets one producer's newest row hide every
later row of another producer whose clock runs behind — for good, since nothing
reads those rows again.

Each test plants a row from another producer far in the future, then lands a
new issue through the journal and builds the class incrementally. The new
issue's rows must arrive.
"""

from __future__ import annotations

from collections.abc import Generator

from conftest import FIELD_HISTORY_SELECTOR, Scenario
from helpers import LATER_SYNC, event, field, issue, item, status
from phased import Build, phased

FAR_FUTURE_MS = 4_102_444_800_000

STATUS_FIELD = field("status", name="Status", schema_type="status")
STATUSES = [status("1", name="Open", category_key="new"), status("3", name="In Progress", category_key="indeterminate")]


def _started(key: str, *, extracted_at: str | None = None) -> dict:
    extra = {"extracted_at": extracted_at} if extracted_at else {}
    return event(
        key,
        101,
        "2026-01-06T10:00:00",
        [item("status", frm="1", frm_str="Open", to="3", to_str="In Progress")],
        **extra,
    )


def _issue(key: str, *, extracted_at: str | None = None) -> dict:
    extra = {"extracted_at": extracted_at} if extracted_at else {}
    return issue(key, fields={"status": {"id": "3", "name": "In Progress"}}, **extra)


# The class joins each build, incremental from the second on: the boundary under
# test only exists on an incremental run.
BUILD = f"{FIELD_HISTORY_SELECTOR} class_task_field_history"


def _issues_in_class(scenario: Scenario) -> set[str]:
    rows = scenario.warehouse.rows(
        "SELECT DISTINCT issue_id FROM silver.class_task_field_history FINAL"
        " WHERE insight_source_id = {src:String} AND data_source = 'jira'"
        " AND event_kind IN ('synthetic_initial', 'changelog')",
        {"src": scenario.source},
    )
    return {r["issue_id"] for r in rows}


def _plant_future_row(scenario: Scenario, *, source: str, data_source: str, event_kind: str, field_id: str) -> None:
    """A row another producer wrote, versioned far ahead of the journal's clock."""
    scenario.warehouse.execute(
        "INSERT INTO silver.class_task_field_history SELECT * REPLACE ("
        "  concat(unique_key, '-planted') AS unique_key,"
        "  {source:String} AS insight_source_id,"
        "  {data_source:String} AS data_source,"
        "  {event_kind:String} AS event_kind,"
        "  {field_id:String} AS field_id,"
        "  {version:UInt64} AS _version"
        ") FROM silver.class_task_field_history WHERE insight_source_id = {src:String} LIMIT 1",
        {
            "src": scenario.source,
            "source": source,
            "data_source": data_source,
            "event_kind": event_kind,
            "field_id": field_id,
            "version": FAR_FUTURE_MS,
        },
    )


def _clear_class(scenario: Scenario, other: str) -> None:
    scenario.warehouse.execute(
        "DELETE FROM silver.class_task_field_history WHERE insight_source_id IN ({src:String}, {other:String})"
        " SETTINGS mutations_sync = 2",
        {"src": scenario.source, "other": other},
    )


def _boundary(scenario: Scenario, *, other: str, data_source: str, event_kind: str, field_id: str) -> Generator[Build]:
    """Land TST-1, plant a far-future row of another producer, land TST-2."""
    scenario.seed(fields=[STATUS_FIELD], issues=[_issue("TST-1")], events=[_started("TST-1")], statuses=STATUSES)
    yield Build(BUILD)
    assert _issues_in_class(scenario) == {"TST-1"}

    _plant_future_row(scenario, source=other, data_source=data_source, event_kind=event_kind, field_id=field_id)

    scenario.seed(
        fields=[],
        issues=[_issue("TST-2", extracted_at=LATER_SYNC)],
        events=[_started("TST-2", extracted_at=LATER_SYNC)],
    )
    yield Build(BUILD, full_refresh=False)


# The class table outlives the test; a planted far-future row must not.
@phased
def test_another_connectors_newer_rows_do_not_hide_the_journal(scenario: Scenario) -> None:
    other = f"{scenario.source}-another"
    try:
        yield from _boundary(scenario, other=other, data_source="github", event_kind="changelog", field_id="status")

        assert _issues_in_class(scenario) == {"TST-1", "TST-2"}, "the journal's later issue must reach the class"
    finally:
        _clear_class(scenario, other)


@phased
def test_a_sibling_producer_of_the_same_connection_does_not_hide_the_journal(scenario: Scenario) -> None:
    """The comment lifecycle arm shares the journal's connection and data source
    but stamps build time, so the boundary has to tell the two apart."""
    try:
        yield from _boundary(
            scenario, other=scenario.source, data_source="jira", event_kind="lifecycle", field_id="comment"
        )

        assert _issues_in_class(scenario) == {"TST-1", "TST-2"}, "the journal's later issue must reach the class"
    finally:
        _clear_class(scenario, scenario.source)
