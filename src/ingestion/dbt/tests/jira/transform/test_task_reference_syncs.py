from __future__ import annotations

import json
import uuid
from collections.abc import Generator

import pytest
import test_task_references as fixtures
from batch import case
from conftest import Scenario
from helpers import OTHER_TENANT, SOURCE_ID, TENANT_ID, event, item
from phased import Build, phased

Rows = list[dict[str, object]]

SELECTOR = fixtures.SELECTOR
BUILD = f"{SELECTOR} class_task_references"

PHASES = ("initial", "unchanged", "comment_edited", "comment_deleted", "field_edited", "link_removed", "target_moved")


def _references(scenario: Scenario, sources: list[str] | None = None) -> Rows:
    return scenario.warehouse.rows(
        "SELECT unique_key, insight_source_id, issue_id, id_readable, target_id, target_key,"
        " found_in, found_ref, found_kind, is_current, toString(first_seen_at) AS first_seen_at"
        " FROM silver.class_task_references FINAL"
        " WHERE insight_source_id IN {sources:Array(String)} ORDER BY unique_key",
        {"sources": sources or [scenario.source]},
    )


def _snapshot(*, at: str, summary: str, linked: bool) -> dict[str, object]:
    snapshot = dict(fixtures.ISSUES[0])
    fields = json.loads(str(snapshot["custom_fields_json"]))
    fields["summary"] = summary
    if not linked:
        fields["issuelinks"] = []
    snapshot.update(
        custom_fields_json=json.dumps(fields),
        _airbyte_raw_id=str(uuid.uuid4()),
        _airbyte_extracted_at=at,
        updated=at,
        collected_at=at,
    )
    return snapshot


def _syncs_bronze() -> list[tuple[str, dict[str, Rows]]]:
    """What each sync lands before the build that follows it."""
    missing_parent = fixtures._comment("9004", fixtures._doc(fixtures._text("DEF-3")), "2026-05-02T03:00:00")
    missing_parent["jira_id"] = None
    return [
        (
            "initial",
            {
                "fields": fixtures.FIELDS,
                "issues": fixtures.ISSUES,
                "events": [
                    *fixtures.EVENTS,
                    event(
                        "APP-1",
                        103,
                        "2026-01-07T10:00:00",
                        [item("issuelinks", to="DEF-8", to_str="This issue blocks DEF-8")],
                        jira_id=fixtures.POINTING_ID,
                    ),
                ],
                "comments": fixtures.COMMENTS,
                "project_details": fixtures.PROJECTS,
            },
        ),
        ("unchanged", {}),
        (
            "comment_edited",
            {
                "comments": [
                    fixtures._comment(
                        fixtures.LIVE_COMMENT, fixtures._doc(fixtures._text("DEF-2")), "2026-04-02T03:00:00"
                    )
                ]
            },
        ),
        (
            "comment_deleted",
            {
                "comments": [
                    fixtures._comment("9003", fixtures._doc(fixtures._text("No reference")), "2026-05-02T03:00:00"),
                    missing_parent,
                ]
            },
        ),
        (
            "field_edited",
            {
                "issues": [_snapshot(at="2026-05-03T03:00:00", summary="DEF-2", linked=True)],
                "events": [
                    event(
                        "APP-1",
                        102,
                        "2026-05-03T02:00:00",
                        [item("summary", frm_str="Follow-up of DEF-6", to_str="DEF-2")],
                        extracted_at="2026-05-03T03:00:00",
                        jira_id=fixtures.POINTING_ID,
                    )
                ],
            },
        ),
        ("link_removed", {"issues": [_snapshot(at="2026-05-04T03:00:00", summary="DEF-2", linked=False)]}),
        ("target_moved", {"issues": [fixtures._def(2, key="NEW-2", extracted_at="2026-05-05T03:00:00")]}),
    ]


def _syncs(scenario: Scenario, until: str) -> Generator[Build, None, dict[str, Rows]]:
    """The syncs up to `until`, each one incremental after the first: the
    references of this scenario after every one."""
    phases: dict[str, Rows] = {}
    for name, rows in _syncs_bronze():
        if rows:
            scenario.seed(**{"fields": [], "issues": [], **rows})
        yield Build(BUILD, full_refresh=not phases)
        phases[name] = _references(scenario)
        if name == until:
            return phases
    raise ValueError(f"no sync named {until}")


@phased
def test_an_unchanged_sync_preserves_the_exact_reference_set(scenario: Scenario) -> None:
    syncs = yield from _syncs(scenario, "unchanged")
    assert syncs["initial"]
    assert syncs["unchanged"] == syncs["initial"]


@pytest.mark.parametrize("phase", PHASES)
@phased
def test_every_sync_keeps_one_row_per_reference(scenario: Scenario, phase: str) -> None:
    syncs = yield from _syncs(scenario, phase)
    keys = [row["unique_key"] for row in syncs[phase]]
    assert len(keys) == len(set(keys))


@phased
def test_an_edited_comment_replaces_its_previous_reference(scenario: Scenario) -> None:
    syncs = yield from _syncs(scenario, "comment_edited")
    rows = [row for row in syncs["comment_edited"] if row["found_in"] == "comment"]
    assert [(row["found_ref"], row["target_key"], row["target_id"]) for row in rows] == [
        (fixtures.LIVE_COMMENT, "DEF-2", "2002")
    ]


@phased
def test_a_deleted_comment_leaves_no_silver_reference(scenario: Scenario) -> None:
    syncs = yield from _syncs(scenario, "comment_deleted")
    assert not [row for row in syncs["comment_deleted"] if row["found_in"] == "comment"]


@phased
def test_a_comment_without_an_issue_id_creates_no_reference(scenario: Scenario) -> None:
    syncs = yield from _syncs(scenario, "comment_deleted")
    assert not [row for row in syncs["comment_deleted"] if row["found_ref"] == "9004"]


@phased
def test_an_edited_field_keeps_the_old_reference_as_history(scenario: Scenario) -> None:
    syncs = yield from _syncs(scenario, "field_edited")
    rows = [row for row in syncs["field_edited"] if row["found_in"] == "field" and row["found_ref"] == "summary"]
    assert {(row["target_key"], row["is_current"]) for row in rows} == {("DEF-6", 0), ("DEF-2", 1)}


@phased
def test_a_removed_link_with_changelog_remains_historical(scenario: Scenario) -> None:
    syncs = yield from _syncs(scenario, "link_removed")
    rows = [
        row for row in syncs["link_removed"] if row["found_in"] == "link" and row["issue_id"] == fixtures.POINTING_ID
    ]
    assert [(row["target_key"], row["is_current"]) for row in rows] == [("DEF-8", 0)]


@phased
def test_a_moved_target_keeps_its_reference_identity(scenario: Scenario) -> None:
    syncs = yield from _syncs(scenario, "target_moved")
    before = {row["unique_key"]: row for row in syncs["link_removed"] if row["target_id"] == "2002"}
    after = {row["unique_key"]: row for row in syncs["target_moved"] if row["target_id"] == "2002"}
    assert before
    assert before.keys() == after.keys()
    assert {row["target_key"] for row in after.values()} == {"NEW-2"}


def _stamp(records: Rows, *, source: str, tenant: str) -> Rows:
    return [
        {
            **record,
            "insight_source_id": source,
            "insight_tenant_id": tenant,
            "unique_key": str(record["unique_key"]).replace(SOURCE_ID, source).replace(TENANT_ID, tenant),
        }
        for record in records
    ]


# Suffixes of the constant source, so the batch re-addresses each to a source of
# this scenario's own.
NATIVE_SOURCES = [
    (f"{SOURCE_ID}-a", TENANT_ID, "2001"),
    (f"{SOURCE_ID}-b", TENANT_ID, "2002"),
    (f"{SOURCE_ID}-c", OTHER_TENANT, "2003"),
]


def _native_comment(target_id: str) -> Rows:
    key = f"DEF-{int(target_id) - 2000}"
    older = fixtures._comment("9001", fixtures._doc(fixtures._text("DEF-9")), "2026-03-01T03:00:00")
    newer = fixtures._comment("9001", fixtures._doc(fixtures._text(key)), "2026-04-01T03:00:00")
    return [older, newer]


@case(
    fields=[r for s, t, _ in NATIVE_SOURCES for r in _stamp(fixtures.FIELDS, source=s, tenant=t)],
    issues=[r for s, t, _ in NATIVE_SOURCES for r in _stamp(fixtures.ISSUES, source=s, tenant=t)],
    events=[r for s, t, _ in NATIVE_SOURCES for r in _stamp(fixtures.EVENTS, source=s, tenant=t)],
    project_details=[r for s, t, _ in NATIVE_SOURCES for r in _stamp(fixtures.PROJECTS, source=s, tenant=t)],
    comments=[r for s, t, target in NATIVE_SOURCES for r in _stamp(_native_comment(target), source=s, tenant=t)],
    selector="class_task_references",
)
def test_native_comment_ids_are_isolated_between_sources_and_tenants(scenario: Scenario) -> None:
    sources = [(source.replace(SOURCE_ID, scenario.source, 1), target_id) for source, _, target_id in NATIVE_SOURCES]
    rows = _references(scenario, [source for source, _ in sources])
    comments = [row for row in rows if row["found_in"] == "comment"]
    assert {(row["insight_source_id"], row["issue_id"], row["target_id"]) for row in comments} == {
        (source, fixtures.POINTING_ID, target_id) for source, target_id in sources
    }
    assert len(comments) == len(sources)


def _preview_overflow() -> dict[str, object]:
    snapshot = dict(fixtures.ISSUES[0])
    fields = json.loads(str(snapshot["custom_fields_json"]))
    fields["description"] = fixtures._doc(fixtures._text("x " * 500 + "DEF-2"))
    snapshot["custom_fields_json"] = json.dumps(fields)
    return snapshot


@case(
    fields=fixtures.FIELDS,
    issues=[_preview_overflow(), *fixtures.ISSUES[1:]],
    project_details=fixtures.PROJECTS,
    selector="class_task_references",
)
def test_issue_keys_beyond_the_field_preview_are_scanned(scenario: Scenario) -> None:
    rows = _references(scenario)

    description = [row for row in rows if row["found_in"] == "field" and row["found_ref"] == "description"]
    assert [(row["target_key"], row["target_id"], row["is_current"]) for row in description] == [("DEF-2", "2002", 1)]


def test_an_empty_connector_build_leaves_no_references(scenario: Scenario) -> None:
    scenario.warehouse.execute("TRUNCATE TABLE IF EXISTS silver.class_task_references")
    everything = "SELECT unique_key FROM silver.class_task_references FINAL"

    scenario.build(BUILD)
    assert scenario.warehouse.rows(everything) == []
    scenario.build(BUILD, full_refresh=False)
    assert scenario.warehouse.rows(everything) == []
