"""An issue closes when it last ENTERS a done-category status, not at its last done event.

A move between two done statuses (Resolved → Closed, Closed → Verified) is
bookkeeping after the close; counting it would shift the closed date and every
duration that ends there. A reopen followed by a fresh close is a new entry and
moves the close forward. An issue created in a done status entered it at birth, unless the source
dates the value it was seeded with: then that date is the entry.

Seeds `silver.class_task_field_history`, `class_task_statuses` and
`class_task_users` directly: the subject is what gold does with them, as in
`test_title_role`.
"""

from __future__ import annotations

from datetime import UTC, datetime
from typing import Any, NamedTuple

import pytest
from conftest import Warehouse

SOURCE = "jira-final-close-test"
TENANT = "33333333-3333-3333-3333-333333333333"
ACTOR = "close-actor"

OPEN = "1"
IN_PROGRESS = "3"
REOPENED = "4"
RESOLVED = "5"
CLOSED = "6"
VERIFIED = "10"

STATUSES = {
    OPEN: "new",
    IN_PROGRESS: "in_progress",
    REOPENED: "new",
    RESOLVED: "done",
    CLOSED: "done",
    VERIFIED: "done",
}

ORDER_BAND = {"synthetic_initial": 0, "changelog": 1, "snapshot_diff": 2}


class Lifecycle(NamedTuple):
    issue: str
    created_in: str
    moves: list[tuple[str, str]]
    closes_at: datetime | None
    observed: tuple[tuple[str, str], ...] = ()


LIFECYCLES = [
    Lifecycle(
        "CLOSE-1",
        OPEN,
        [("2026-03-02 09:00:00", IN_PROGRESS), ("2026-03-03 09:00:00", RESOLVED), ("2026-03-09 09:00:00", CLOSED)],
        datetime(2026, 3, 3, 9),
    ),
    Lifecycle(
        "CLOSE-2",
        OPEN,
        [("2026-03-03 09:00:00", RESOLVED), ("2026-03-09 09:00:00", CLOSED), ("2026-03-12 09:00:00", VERIFIED)],
        datetime(2026, 3, 3, 9),
    ),
    Lifecycle(
        "REOPEN-1",
        OPEN,
        [
            ("2026-03-03 09:00:00", RESOLVED),
            ("2026-03-04 09:00:00", REOPENED),
            ("2026-03-06 09:00:00", RESOLVED),
            ("2026-03-09 09:00:00", CLOSED),
        ],
        datetime(2026, 3, 6, 9),
    ),
    Lifecycle("BORN-DONE-1", CLOSED, [], datetime(2026, 3, 1, 9)),
    Lifecycle("BORN-DONE-2", CLOSED, [("2026-03-09 09:00:00", VERIFIED)], datetime(2026, 3, 1, 9)),
    Lifecycle("OPEN-1", OPEN, [("2026-03-02 09:00:00", IN_PROGRESS)], None),
    Lifecycle("SEEDED-DONE-1", CLOSED, [], datetime(2026, 3, 20, 9), observed=(("2026-03-20 09:00:00", CLOSED),)),
    Lifecycle(
        "OBSERVED-DONE-1",
        OPEN,
        [("2026-03-03 09:00:00", RESOLVED)],
        datetime(2026, 3, 3, 9),
        observed=(("2026-03-20 09:00:00", CLOSED),),
    ),
]

CREATED_AT = "2026-03-01 09:00:00"

CLEAR_SOURCE = (
    "DELETE FROM silver.class_task_field_history WHERE insight_source_id = {src:String}",
    "DELETE FROM silver.class_task_users WHERE insight_source_id = {src:String}",
    "DELETE FROM silver.class_task_statuses WHERE insight_source_id = {src:String}",
)


def event_order(at: str, band: int, rank: int) -> int:
    millis = int(datetime.fromisoformat(at).replace(tzinfo=UTC).timestamp() * 1000)
    return millis * 1_000_000 + band * 100_000 + rank


def journal_row(issue: str, field_id: str, value: str | None, *, at: str, rank: int, kind: str) -> dict[str, Any]:
    values = [] if value is None else [value]
    event_id = {"synthetic_initial": f"initial:{issue}", "snapshot_diff": f"snapshot_diff:{issue}"}.get(
        kind, f"{issue}-{at}"
    )
    return {
        "unique_key": f"{issue}-{field_id}-{event_id}",
        "insight_source_id": SOURCE,
        "data_source": "jira",
        "issue_id": issue,
        "id_readable": issue,
        "event_id": event_id,
        "event_at": at,
        "event_kind": kind,
        "event_order": event_order(at, ORDER_BAND[kind], rank),
        "_seq": rank,
        "author_id": ACTOR,
        "field_id": field_id,
        "field_name": field_id,
        "field_cardinality": "single",
        "delta_action": "set",
        "value_ids": values,
        "value_displays": values,
        "value_id_type": "none",
        "collected_at": at,
        "_version": 1,
    }


def journal(lifecycle: Lifecycle) -> list[dict[str, Any]]:
    initial = [
        journal_row(lifecycle.issue, "created", None, at=CREATED_AT, rank=0, kind="synthetic_initial"),
        journal_row(lifecycle.issue, "status", lifecycle.created_in, at=CREATED_AT, rank=1, kind="synthetic_initial"),
        journal_row(lifecycle.issue, "assignee", ACTOR, at=CREATED_AT, rank=2, kind="synthetic_initial"),
    ]
    moves = [journal_row(lifecycle.issue, "status", s, at=at, rank=0, kind="changelog") for at, s in lifecycle.moves]
    observed = [
        journal_row(lifecycle.issue, "status", s, at=at, rank=0, kind="snapshot_diff") for at, s in lifecycle.observed
    ]
    return initial + moves + observed


def status_row(status_id: str, category: str) -> dict[str, Any]:
    return {
        "unique_key": f"{SOURCE}-status-{status_id}",
        "insight_source_id": SOURCE,
        "data_source": "jira",
        "status_id": status_id,
        "status_name": f"status {status_id}",
        "status_category": category,
        "collected_at": CREATED_AT,
        "_version": 1,
    }


@pytest.fixture(scope="module")
def built(warehouse: Warehouse) -> Warehouse:
    for statement in CLEAR_SOURCE:
        warehouse.execute(statement, {"src": SOURCE})

    warehouse.insert(
        "silver.class_task_users",
        [
            {
                "unique_key": f"{SOURCE}-{ACTOR}",
                "insight_tenant_id": TENANT,
                "insight_source_id": SOURCE,
                "data_source": "jira",
                "user_id": ACTOR,
                "email": "close-actor@example.com",
                "display_name": "Close Actor",
                "collected_at": CREATED_AT,
                "_version": 1,
            }
        ],
    )
    warehouse.insert("silver.class_task_statuses", [status_row(s, c) for s, c in STATUSES.items()])
    warehouse.insert("silver.class_task_field_history", [r for lc in LIFECYCLES for r in journal(lc)])

    # The role view is a parent gold reads by name, and `+task_issue_state` would
    # drag in the silver unions, whose other arms this warehouse does not have.
    warehouse.dbt(
        "run",
        "--select",
        "task_field_roles_current",
        "task_issue_state",
        "task_status_spans",
        "account_assignment",
        "task_status_entries",
        "task_issue_outcomes",
        "--full-refresh",
    )
    return warehouse


@pytest.mark.parametrize("lifecycle", LIFECYCLES, ids=[lc.issue for lc in LIFECYCLES])
def test_an_issue_closes_at_its_last_entry_into_done(built: Warehouse, lifecycle: Lifecycle) -> None:
    rows = built.rows(
        "SELECT final_close_at FROM insight.task_issue_state"
        " WHERE insight_source_id = {src:String} AND issue_id = {issue:String}",
        {"src": SOURCE, "issue": lifecycle.issue},
    )

    assert [r["final_close_at"] for r in rows] == [lifecycle.closes_at], f"wrong close for {lifecycle.issue}"


def test_the_last_close_of_finished_work_is_that_entry(built: Warehouse) -> None:
    rows = built.rows(
        "SELECT issue_id, max(outcome_at) AS closed_at FROM insight.task_issue_outcomes"
        " WHERE insight_source_id = {src:String} AND stage = 'close' GROUP BY issue_id",
        {"src": SOURCE},
    )

    assert {r["issue_id"]: r["closed_at"] for r in rows} == {
        lc.issue: lc.closes_at for lc in LIFECYCLES if lc.closes_at
    }


def test_a_move_between_done_statuses_keeps_its_span(built: Warehouse) -> None:
    """The tail span of a done issue must not be cut at the close: after a
    Resolved → Closed move it starts after the close, and ending it there would
    drop the span from the timeline."""
    spans = built.rows(
        "SELECT interval_start, status_category, duration_seconds FROM insight.task_status_spans"
        " WHERE insight_source_id = {src:String} AND issue_id = 'CLOSE-1' ORDER BY interval_start",
        {"src": SOURCE},
    )

    assert [(s["interval_start"], s["status_category"], s["duration_seconds"]) for s in spans] == [
        (datetime(2026, 3, 1, 9), "new", 86400.0),
        (datetime(2026, 3, 2, 9), "in_progress", 86400.0),
        (datetime(2026, 3, 3, 9), "done", 6 * 86400.0),
        (datetime(2026, 3, 9, 9), "done", 0.0),
    ]
