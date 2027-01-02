"""The tenant delete leaves no row of the tenant, also a row a writer adds after the first count."""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass, field

import pytest
from tenant_delete import _apply, _apply_with_jobs
from tenant_delete_plan import Action, Line, Server, Step

SYNC_EVENTS = Step(Server.CLICKHOUSE, "ingestion_history.sync_events", Action.DELETE, "1")
PEOPLE = Step(Server.CLICKHOUSE, "silver.class_people", Action.DELETE, "1")
AUDIT = Step(Server.CLICKHOUSE, "dbt_test__audit", Action.DROP, "1")
SCORES = Step(Server.CLICKHOUSE, "presentation.scores", Action.BLOCKER, "1")
SOURCES = Step(Server.MARIADB, "insight.sources", Action.DELETE, "1")
DATASET = Step(Server.CLICKHOUSE, "insight_datasets.ds_orders_1", Action.REMOVE, "1")


@dataclass
class Rows:
    """Rows of the tenant per step. `late` is what a writer adds after the first delete statement."""

    held: dict[Step, int]
    late: dict[Step, int] = field(default_factory=dict)
    #: A step whose delete changes nothing.
    stuck: Step | None = None

    def write_late(self) -> None:
        for step, rows in self.late.items():
            self.held[step] = self.held.get(step, 0) + rows
        self.late = {}

    def remove(self, step: Step) -> int:
        if step == self.stuck:
            return 0
        return self.held.pop(step, 0)


@dataclass
class FakeClickHouse:
    rows: Rows
    ran: list[Step] = field(default_factory=list)

    def counts(self, steps: Sequence[Step]) -> dict[Step, int]:
        return {step: self.rows.held.get(step, 0) for step in steps}

    def run(self, step: Step) -> None:
        self.ran.append(step)
        self.rows.write_late()
        self.rows.remove(step)


@dataclass
class FakeMariaDB:
    """REPEATABLE READ: the first count takes a snapshot. A commit or `end_read` ends it."""

    rows: Rows
    snapshot: dict[Step, int] | None = None

    def count(self, step: Step) -> int:
        if self.snapshot is None:
            self.snapshot = dict(self.rows.held)
        return self.snapshot.get(step, 0)

    def end_read(self) -> None:
        self.snapshot = None

    def delete(self, steps: Sequence[Step]) -> list[Line]:
        self.snapshot = None
        return [Line(step, self.rows.remove(step)) for step in steps]


def _lines(rows: Rows, steps: Sequence[Step]) -> list[Line]:
    return [Line(step, rows.held.get(step, 0)) for step in steps]


def test_a_row_written_after_the_first_count_is_deleted_and_reported() -> None:
    rows = Rows(held={PEOPLE: 2, SOURCES: 1, SCORES: 5}, late={SYNC_EVENTS: 1})
    ch_lines = _lines(rows, [SYNC_EVENTS, PEOPLE, SCORES])
    maria_lines = _lines(rows, [SOURCES])

    report = {line.step: line.rows for line in _apply(FakeClickHouse(rows), FakeMariaDB(rows), ch_lines, maria_lines)}

    assert rows.held == {SCORES: 5}
    assert report == {SOURCES: 1, SYNC_EVENTS: 1, PEOPLE: 2, SCORES: 5}


@pytest.mark.parametrize("stuck", [SYNC_EVENTS, SOURCES], ids=["clickhouse", "mariadb"])
def test_a_row_the_delete_cannot_remove_fails_the_run(stuck: Step) -> None:
    rows = Rows(held={PEOPLE: 1, SOURCES: 1}, late={SYNC_EVENTS: 1}, stuck=stuck)

    with pytest.raises(RuntimeError, match=stuck.relation):
        _apply(
            FakeClickHouse(rows), FakeMariaDB(rows), _lines(rows, [SYNC_EVENTS, PEOPLE, AUDIT]), _lines(rows, [SOURCES])
        )


def test_an_owned_dataset_table_is_removed_also_when_it_holds_no_row_of_the_tenant() -> None:
    rows = Rows(held={PEOPLE: 1})
    ch = FakeClickHouse(rows)

    _apply(ch, FakeMariaDB(rows), _lines(rows, [PEOPLE, DATASET]), [])

    assert DATASET in ch.ran


def test_a_failed_dataset_table_drop_leaves_the_mariadb_rows_for_the_next_run() -> None:
    rows = Rows(held={SOURCES: 1, DATASET: 1})

    class FailingClickHouse(FakeClickHouse):
        def run(self, step: Step) -> None:
            raise RuntimeError(f"{step.relation}: ClickHouse refused the statement")

    with pytest.raises(RuntimeError, match=DATASET.relation):
        _apply(FailingClickHouse(rows), FakeMariaDB(rows), _lines(rows, [DATASET]), _lines(rows, [SOURCES]))

    assert rows.held[SOURCES] == 1


def test_a_row_that_a_held_job_writes_during_the_wait_is_deleted_after_the_jobs() -> None:
    rows = Rows(held={SOURCES: 1, PEOPLE: 1})
    written: list[str] = []

    def remove_jobs() -> str:
        assert any("rows deleted" in text for text in written), "the rows report comes before the jobs"
        rows.held[SOURCES] = 1
        rows.held[SYNC_EVENTS] = 2
        return "jobs removed"

    _apply_with_jobs(
        FakeClickHouse(rows),
        FakeMariaDB(rows),
        _lines(rows, [SYNC_EVENTS, PEOPLE]),
        _lines(rows, [SOURCES]),
        remove_jobs,
        written.append,
    )

    assert rows.held == {}
    assert written[1] == "jobs removed"
    assert f"{SOURCES.relation}: 1" in written[2] and f"{SYNC_EVENTS.relation}: 2" in written[2], written[2]


def test_the_rows_report_is_written_when_the_jobs_fail() -> None:
    rows = Rows(held={SOURCES: 1})
    written: list[str] = []

    def remove_jobs() -> str:
        raise RuntimeError("Workers still hold these jobs of the tenant after 600 s")

    with pytest.raises(RuntimeError, match="Workers still hold"):
        _apply_with_jobs(
            FakeClickHouse(rows), FakeMariaDB(rows), [], _lines(rows, [SOURCES]), remove_jobs, written.append
        )

    assert len(written) == 1 and "mariadb: 1 relations checked, 1 rows deleted" in written[0], written


def test_a_row_committed_during_the_wait_is_seen_after_an_earlier_late_row() -> None:
    rows = Rows(held={PEOPLE: 1}, late={SOURCES: 1})
    maria = FakeMariaDB(rows)

    def remove_jobs() -> str:
        rows.held[SOURCES] = 1
        return "jobs removed"

    _apply_with_jobs(
        FakeClickHouse(rows), maria, _lines(rows, [PEOPLE]), _lines(rows, [SOURCES]), remove_jobs, lambda _: None
    )

    assert rows.held == {}, "the second late pass read an old snapshot"
    assert maria.snapshot is None
