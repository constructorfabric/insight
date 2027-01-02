"""A changelog field the catalogue does not contain (spec §3.2).

Absence from `bronze_jira.jira_fields` cannot be classified even in principle:
without a catalogue row there is no `schema_type`, so no separator, no id side
and no cardinality. Before this the join to the classifier was an inner one and
the field's whole history disappeared without a trace — the same defect class as
the reported one, on the one input the design cannot resolve.

What it gets instead is one best-effort row per (issue, field) carrying the last
value as it arrived, plus a registry row so the exclusion is queryable, plus a
test that separates a field deleted long ago from one whose metadata simply has
not arrived yet.
"""

from __future__ import annotations

from collections.abc import Iterator
from typing import Any

from batch import case
from conftest import Scenario, clear_stateful_link_inputs
from helpers import LATER_SYNC, event, field, issue, item
from phased import Build, phased

GHOST = "customfield_19001"
POINTS = "customfield_10001"
POINTS_FIELD = field(POINTS, name="Story Points", schema_type="number")
FIRST_SYNC = "2026-01-01T00:00:00"
FIRST_SYNC_TEXT = "2026-01-01 00:00:00"


def _ghost_history(key: str = "TST-1") -> list[dict[str, Any]]:
    return [
        event(key, 101, "2026-01-06T10:00:00", [item(GHOST, frm=None, frm_str=None, to="7001", to_str="Kernel")]),
        event(
            key, 102, "2026-01-07T10:00:00", [item(GHOST, frm="7001", frm_str="Kernel", to="7002", to_str="Network")]
        ),
    ]


@case(fields=[POINTS_FIELD], issues=[issue("TST-1", fields={POINTS: 5})], events=_ghost_history())
def test_an_uncatalogued_field_keeps_its_last_value(scenario: Scenario) -> None:
    """Two events, no catalogue row: exactly one row, carrying the newest `to`
    side verbatim and stamped with that event's own time.

    Verbatim because the shape is unknowable — parsing a list or an id side here
    would be the guess this design replaces.
    """
    rows = scenario.journal(field=GHOST)
    assert len(rows) == 1
    assert rows[0]["event_kind"] == "unclassified_field"
    assert rows[0]["event_id"] == "unclassified:TST-1"
    assert rows[0]["value_ids"] == ["7002"]
    assert rows[0]["value_displays"] == ["Network"]
    assert rows[0]["event_at"].startswith("2026-01-07 10:00:00")
    # Nothing establishes that the value IS an identifier, so it does not claim
    # to be one.
    assert rows[0]["value_id_type"] == "none"


@case(
    fields=[POINTS_FIELD],
    issues=[issue("TST-1", fields={POINTS: 5})],
    events=[event("TST-1", 101, "2026-01-06T10:00:00", [item(GHOST, to="1", to_str="x")])],
)
def test_the_field_keeps_the_name_the_changelog_gave_it(scenario: Scenario) -> None:
    """The item's own display name is the only naming there is, and it is
    present even when the catalogue row is not."""
    # `helpers.item` puts the field id in both `field` and `fieldId`, which is
    # what Jira does for a field it can still name.
    assert scenario.journal(field=GHOST)[0]["field_id"] == GHOST


@case(
    fields=[POINTS_FIELD, field("votes", name="Votes", schema_type="votes")],
    issues=[issue("TST-1", fields={POINTS: 5})],
    events=[event("TST-1", 101, "2026-01-06T10:00:00", [item("votes", to="3", to_str="3")])],
)
def test_a_classified_field_never_lands_here(scenario: Scenario) -> None:
    """The exclusion is keyed on the WHOLE catalogue. A field that is `ignored`
    or `UNKNOWN` has been looked at and decided, so it must not be swept in as
    unclassifiable."""
    kinds = {r["event_kind"] for r in scenario.journal(issue="TST-1")}
    assert "unclassified_field" not in kinds
    assert [r["field_id"] for r in scenario.journal(issue="TST-1")] == ["created", POINTS]


@case(fields=[POINTS_FIELD], issues=[issue("TST-1", fields={POINTS: 5})], events=_ghost_history())
def test_the_registry_records_the_exclusion(scenario: Scenario) -> None:
    """The exclusion has to be queryable, or it is just a silent drop with extra
    steps."""
    rows = scenario.warehouse.rows(
        "SELECT field_id, field_name, changelog_items, issues_affected,"
        "       toString(newest_event) AS newest_event, metadata_is_missing"
        " FROM staging.jira__task_field_unclassified"
        " WHERE field_id = {field:String} AND insight_source_id = {src:String}",
        {"field": GHOST, "src": scenario.source},
    )
    assert len(rows) == 1
    assert rows[0]["changelog_items"] == 2
    assert rows[0]["issues_affected"] == 1


@case(
    fields=[field(POINTS, name="Story Points", schema_type="number", extracted_at="2026-01-01T00:00:00")],
    issues=[issue("TST-1", fields={POINTS: 5})],
    events=[event("TST-1", 101, "2026-06-01T10:00:00", [item(GHOST, to="7001", to_str="Kernel")])],
)
def test_a_field_whose_metadata_has_not_arrived_yet_fails_the_guard(scenario: Scenario) -> None:
    """The dangerous half of §3.2.

    A field deleted before the connector's first field sync can only have OLD
    events, and there is nothing to do about it. A field created since the last
    sync has events NEWER than that first sync — its metadata is missing, not
    gone, and dropping it silently is the defect this design removes. The guard
    is the event timestamp, and it is the only thing that separates them.
    """
    assert (
        scenario.warehouse.rows(
            "SELECT metadata_is_missing FROM staging.jira__task_field_unclassified"
            " WHERE field_id = {field:String} AND insight_source_id = {src:String}",
            {"field": GHOST, "src": scenario.source},
        )[0]["metadata_is_missing"]
        == 1
    )
    assert not scenario.invariants_hold("assert_jira_unclassified_fields_are_old")


@case(
    fields=[field(POINTS, name="Story Points", schema_type="number", extracted_at="2026-06-01T00:00:00")],
    issues=[issue("TST-1", fields={POINTS: 5})],
    events=[event("TST-1", 101, "2020-01-06T10:00:00", [item(GHOST, to="7001", to_str="Kernel")])],
)
def test_an_ancient_deleted_field_passes_the_guard(scenario: Scenario) -> None:
    """The other half: events older than the catalogue's first sync are what a
    long-deleted field looks like, and the run must not fail on it."""
    assert scenario.invariants_hold("assert_jira_unclassified_fields_are_old")


FIRST_CATALOGUE = [field(POINTS, name="Story Points", schema_type="number", extracted_at=FIRST_SYNC)]
LATER_CATALOGUE = [field(POINTS, name="Story Points", schema_type="number", extracted_at=LATER_SYNC)]


def _forget_the_first_sync(scenario: Scenario) -> None:
    """What a merge of the catalogue's parts leaves: only the later extraction."""
    scenario.warehouse.execute(
        "DELETE FROM bronze_jira.jira_fields WHERE insight_source_id = {src:String} SETTINGS mutations_sync = 2",
        {"src": scenario.source},
    )
    scenario.seed(fields=LATER_CATALOGUE, issues=[])


def _first_syncs(scenario: Scenario) -> list[str]:
    rows = scenario.warehouse.rows(
        "SELECT toString(catalogue_first_sync) AS first_sync"
        " FROM staging.jira__catalogue_first_seen FINAL"
        " WHERE insight_source_id = {src:String}",
        {"src": scenario.source},
    )
    return [row["first_sync"] for row in rows]


@phased
def test_the_first_sync_survives_a_catalogue_that_forgot_it(scenario: Scenario) -> Iterator[Build]:
    """`bronze_jira.jira_fields` keeps only each field's latest extraction once
    its parts merge, so a watermark recomputed from it creeps towards the newest
    sync and an ever-younger set of events counts as "old". The first-seen
    instant is therefore written once and left alone: a later sync may not move it."""
    scenario.seed(fields=FIRST_CATALOGUE, issues=[issue("TST-1", fields={POINTS: 5})])
    yield Build()
    _forget_the_first_sync(scenario)

    yield Build("jira__catalogue_first_seen", full_refresh=False)

    first_syncs = _first_syncs(scenario)
    assert len(first_syncs) == 1, first_syncs
    assert first_syncs[0].startswith(FIRST_SYNC_TEXT), first_syncs


def test_the_first_sync_survives_a_full_refresh_of_a_catalogue_that_forgot_it(scenario: Scenario) -> None:
    """An upgrade's full refresh may not move the first-seen instant either.

    Exclusive: a shared full-refresh build empties the record for every source,
    and this run must refresh the model over a record that holds the first sync."""
    scenario.seed(fields=FIRST_CATALOGUE, issues=[issue("TST-1", fields={POINTS: 5})])
    scenario.build()
    clear_stateful_link_inputs(scenario.warehouse)
    scenario.warehouse.execute("TRUNCATE TABLE IF EXISTS bronze_jira.jira_fields")
    scenario.warehouse.insert("bronze_jira.jira_fields", LATER_CATALOGUE)

    scenario.warehouse.dbt("run", "--select", "jira__catalogue_first_seen", "--full-refresh")

    first_syncs = _first_syncs(scenario)
    assert len(first_syncs) == 1, first_syncs
    assert first_syncs[0].startswith(FIRST_SYNC_TEXT), first_syncs


@phased
def test_two_runs_recording_one_source_keep_the_earlier_boundary(scenario: Scenario) -> Iterator[Build]:
    """Two runs that both found the source unrecorded each append a row; the
    merge must settle on the one that saw the catalogue first, whichever landed
    last."""
    scenario.seed(fields=FIRST_CATALOGUE, issues=[issue("TST-1", fields={POINTS: 5})])
    yield Build()
    _forget_the_first_sync(scenario)
    warehouse = scenario.warehouse
    warehouse.execute("DROP TABLE IF EXISTS staging.jira__catalogue_first_seen_early")
    warehouse.execute(
        "CREATE TABLE staging.jira__catalogue_first_seen_early ENGINE = Memory"
        " AS SELECT * FROM staging.jira__catalogue_first_seen WHERE insight_source_id = {src:String}",
        {"src": scenario.source},
    )
    warehouse.execute(
        "DELETE FROM staging.jira__catalogue_first_seen WHERE insight_source_id = {src:String}"
        " SETTINGS mutations_sync = 2",
        {"src": scenario.source},
    )

    yield Build("jira__catalogue_first_seen", full_refresh=False)
    warehouse.execute(
        "INSERT INTO staging.jira__catalogue_first_seen SELECT * FROM staging.jira__catalogue_first_seen_early"
    )
    warehouse.execute("DROP TABLE staging.jira__catalogue_first_seen_early")

    first_syncs = _first_syncs(scenario)
    assert len(first_syncs) == 1, first_syncs
    assert first_syncs[0].startswith(FIRST_SYNC_TEXT), first_syncs


@case(fields=[POINTS_FIELD], issues=[issue("TST-1", fields={POINTS: 5})], events=_ghost_history())
def test_a_source_recorded_under_two_tenants_counts_each_changelog_item_once(scenario: Scenario) -> None:
    """The catalogue record keeps one row per tenant and source, so a source can
    appear under an empty tenant beside its own. The registry reads its own
    tenant's boundary, without multiplying the changelog items."""
    own_boundary = min(_first_syncs(scenario))
    scenario.warehouse.execute(
        "INSERT INTO staging.jira__catalogue_first_seen"
        " (unique_key, insight_tenant_id, insight_source_id, catalogue_first_sync, recorded_at, _version)"
        " SELECT concat('-', insight_source_id), '', insight_source_id,"
        "        catalogue_first_sync - INTERVAL 1 DAY, recorded_at, _version + 86400000"
        " FROM staging.jira__catalogue_first_seen FINAL"
        " WHERE insight_source_id = {src:String}",
        {"src": scenario.source},
    )

    rows = scenario.warehouse.rows(
        "SELECT changelog_items, issues_affected, toString(catalogue_first_sync) AS first_sync"
        " FROM staging.jira__task_field_unclassified"
        " WHERE field_id = {field:String} AND insight_source_id = {src:String}",
        {"field": GHOST, "src": scenario.source},
    )

    assert len(rows) == 1, rows
    assert rows[0]["changelog_items"] == 2, f"each changelog item should count once: {rows}"
    assert rows[0]["issues_affected"] == 1, rows
    assert rows[0]["first_sync"] == own_boundary, f"should keep its own tenant's boundary: {rows}"
