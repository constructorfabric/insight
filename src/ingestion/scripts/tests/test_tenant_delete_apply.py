"""The tenant delete leaves no row of the tenant, also a row a writer adds after the first count."""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass, field

import pytest
from tenant_delete import _apply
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
    rows: Rows

    def count(self, step: Step) -> int:
        return self.rows.held.get(step, 0)

    def delete(self, steps: Sequence[Step]) -> list[Line]:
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
