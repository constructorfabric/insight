"""The tenant delete counts many ClickHouse tables per statement and still names a table that fails."""

from __future__ import annotations

import math
import re
from dataclasses import dataclass, field

import pytest
from tenant_delete import COUNT_CHUNK, ClickHouse
from tenant_delete_plan import Action, Server, Step, qualified

BATCHED = re.compile(r"SELECT (\d+) AS step, count\(\) AS n FROM (\S+) WHERE")
SINGLE = re.compile(r"^SELECT count\(\) FROM (\S+) WHERE")


def _steps(count: int) -> list[Step]:
    return [Step(Server.CLICKHOUSE, f"silver.table_{index}", Action.DELETE, "1") for index in range(count)]


@dataclass
class FakeServer(ClickHouse):
    """Answers count statements from `held`, in reverse order. Refuses every statement that reads `broken`."""

    held: dict[str, int]
    broken: str | None = None
    statements: list[str] = field(default_factory=list)

    def rows(self, sql: str) -> list[list[str]]:
        self.statements.append(sql)
        if self.broken is not None and qualified(self.broken) in sql:
            raise RuntimeError(f"ClickHouse refused the statement: {sql}\nCode: 60. Unknown table")
        if single := SINGLE.match(sql):
            return [[str(self._held(single.group(1)))]]
        answers = [[position, str(self._held(table))] for position, table in BATCHED.findall(sql)]
        return answers[::-1]

    def _held(self, table: str) -> int:
        return next(rows for relation, rows in self.held.items() if qualified(relation) == table)


@pytest.mark.parametrize("tables", [1, COUNT_CHUNK, COUNT_CHUNK + 1, 3 * COUNT_CHUNK - 7])
def test_each_table_gets_its_own_count_in_chunks_of_tables(tables: int) -> None:
    steps = _steps(tables)
    server = FakeServer(held={step.relation: index for index, step in enumerate(steps)})

    found = server.counts(steps)

    assert found == {step: index for index, step in enumerate(steps)}
    assert len(server.statements) == math.ceil(tables / COUNT_CHUNK), f"tables: {tables}"


def test_a_refused_batch_is_counted_table_by_table_and_the_error_names_the_table(
    capsys: pytest.CaptureFixture[str],
) -> None:
    steps = _steps(2 * COUNT_CHUNK)
    broken = steps[COUNT_CHUNK + 7].relation
    server = FakeServer(held={step.relation: 1 for step in steps}, broken=broken)

    with pytest.raises(RuntimeError, match=re.escape(qualified(broken))) as refused:
        server.counts(steps)

    assert SINGLE.search(str(refused.value).removeprefix("ClickHouse refused the statement: "))
    assert capsys.readouterr().err.splitlines() == [
        f"Count of tables {COUNT_CHUNK + 1}-{2 * COUNT_CHUNK} in one statement failed: "
        "Code: 60. Unknown table. The tool counts each table of this chunk alone."
    ]


def test_no_counts_for_no_steps_and_no_statement() -> None:
    server = FakeServer(held={})

    assert server.counts([]) == {}
    assert server.statements == []
