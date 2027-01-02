"""Delete the ClickHouse and MariaDB rows and the insight-v3-core Redis jobs of one suspended tenant.

    python3 tenant_delete.py --tenant <uuid>           # dry run: rows per relation
    python3 tenant_delete.py --tenant <uuid> --apply   # delete them

The chart decides whether the delete may run: INSIGHT_TENANTS holds every tenant of
the install, INSIGHT_SUSPENDED_TENANTS the suspended ones (JSON lists of UUIDs).
The catalogue (`src/ingestion/config/tenant-stores.yaml`) decides what to do with each
relation. Runbook: "Delete the data of a tenant" in deploy/gitops/README.md.

Env: CLICKHOUSE_URL, CLICKHOUSE_USER, CLICKHOUSE_PASSWORD, CLICKHOUSE_CLUSTER_MODE as
`lib/ch-exec.sh` reads them; MARIADB_HOST, MARIADB_PORT, MARIADB_USER, MARIADB_PASSWORD;
V3_ALERTS_REDIS_URL, V3_SCORING_REDIS_URL and their *_PASSWORD (unset: no insight-v3-core queues there).
Exit codes: 0 done, 2 refused (nothing changed), 1 failed.
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
import uuid
from collections.abc import Callable, Iterable, Sequence
from pathlib import Path
from typing import Protocol

import pymysql
import redis
import tenant_delete_jobs as jobs
from pydantic import TypeAdapter, ValidationError
from tenant_delete_plan import (
    Action,
    ForeignKey,
    Line,
    PlanError,
    Step,
    Table,
    clickhouse_steps,
    dataset_registries,
    dataset_tables_query,
    late_report,
    mariadb_steps,
    mixed,
    qualified,
    refusal,
    removing_owned_tables,
    report,
)
from tenant_stores import CATALOGUE_PATH, Catalogue, Relation, load

CH_EXEC = Path(__file__).resolve().parent / "lib/ch-exec.sh"
CLICKHOUSE_SYSTEM_DATABASES = ("system", "INFORMATION_SCHEMA", "information_schema")
MARIADB_SYSTEM_DATABASES = ("mysql", "information_schema", "performance_schema", "sys")

EXIT_FAILED = 1
EXIT_REFUSED = 2
#: Tables counted in one ClickHouse statement.
#: INVARIANT: keep it small. In cluster mode, all counts of one statement share one
#: CH_HTTP_MAX_TIME_S limit (`lib/ch-exec.sh`). It also keeps a statement below max_query_size.
COUNT_CHUNK = 50

_TENANTS = TypeAdapter(list[uuid.UUID])


class Refused(Exception):
    """The delete may not run. Nothing was changed."""


def _tables(rows: Iterable[Sequence[object]]) -> list[Table]:
    """Rows of (database, table, kind, column, type) as one Table per relation."""
    columns: dict[tuple[str, str], dict[str, str]] = {}
    kinds: dict[tuple[str, str], str] = {}
    for database, table, kind, column, column_type in rows:
        key = (str(database), str(table))
        columns.setdefault(key, {})[str(column)] = str(column_type)
        kinds[key] = str(kind)
    return [Table(Relation(*key, cols), kinds[key]) for key, cols in sorted(columns.items())]


def _excluded(names: Sequence[str]) -> str:
    return ", ".join(f"'{name}'" for name in names)


def count_statement(steps: Sequence[Step]) -> str:
    """One statement that counts the rows of each step. Each answer row is (position of the step, rows)."""
    return " UNION ALL ".join(
        f"SELECT {position} AS step, count() AS n FROM {qualified(step.relation)} WHERE {step.where}"
        for position, step in enumerate(steps)
    )


def _first_answer_line(error: RuntimeError) -> str:
    """The first line of the ClickHouse answer. The line before it is the statement, which can be long."""
    lines = [line for line in str(error).splitlines() if line.strip()]
    if len(lines) > 1:
        return lines[1]
    return lines[0] if lines else "no answer"


def counted(steps: Sequence[Step], rows: Sequence[Sequence[str]]) -> dict[Step, int]:
    """The answer of `count_statement`, in the order of the steps."""
    found = {int(position): int(count) for position, count in rows}
    missing = [step.relation for position, step in enumerate(steps) if position not in found]
    if missing or len(found) != len(steps):
        raise RuntimeError(f"ClickHouse did not count every relation: {', '.join(missing) or 'extra rows'}")
    return {step: found[position] for position, step in enumerate(steps)}


class ClickHouse:
    """Statements through `lib/ch-exec.sh`, which carries the cluster session when the install has one."""

    def rows(self, sql: str) -> list[list[str]]:
        done = subprocess.run(
            ["bash", "-c", 'source "$0" && ch_rows "$1"', str(CH_EXEC), sql],
            capture_output=True,
            text=True,
            check=False,
        )
        if done.returncode != 0:
            raise RuntimeError(f"ClickHouse refused the statement: {sql}\n{done.stdout}{done.stderr}".rstrip())
        return [line.split("\t") for line in done.stdout.splitlines() if line]

    def tables(self) -> list[Table]:
        return _tables(
            self.rows(
                "SELECT c.database, c.table, t.engine, c.name, c.type FROM system.columns AS c "
                "INNER JOIN system.tables AS t ON t.database = c.database AND t.name = c.table "
                f"WHERE c.database NOT IN ({_excluded(CLICKHOUSE_SYSTEM_DATABASES)})"
            )
        )

    def count(self, step: Step) -> int:
        return int(self.rows(f"SELECT count() FROM {qualified(step.relation)} WHERE {step.where}")[0][0])

    def counts(self, steps: Sequence[Step]) -> dict[Step, int]:
        """Rows per step, many tables per statement."""
        found: dict[Step, int] = {}
        for start in range(0, len(steps), COUNT_CHUNK):
            chunk = steps[start : start + COUNT_CHUNK]
            try:
                found.update(counted(chunk, self.rows(count_statement(chunk))))
            except RuntimeError as error:
                sys.stderr.write(
                    f"Count of tables {start + 1}-{start + len(chunk)} in one statement failed: "
                    f"{_first_answer_line(error)}. The tool counts each table of this chunk alone.\n"
                )
                # SAFETY: a refused batch does not say which table failed. Count one by one,
                # so the error names the statement and its table.
                found.update({step: self.count(step) for step in chunk})
        return found

    def run(self, step: Step) -> None:
        if step.action is Action.DROP:
            self.rows(f"DROP TABLE IF EXISTS {qualified(step.relation)}")
            return
        self.rows(f"ALTER TABLE {qualified(step.relation)} DELETE WHERE {step.where} SETTINGS mutations_sync = 2")
        if step.action is Action.REMOVE:
            self._drop_if_empty(step)

    def _drop_if_empty(self, step: Step) -> None:
        # SAFETY: the registry names one tenant for the table, but drop it only when no row of any tenant is left.
        left = int(self.rows(f"SELECT count() FROM {qualified(step.relation)}")[0][0])
        if left:
            raise RuntimeError(f"{step.relation}: {left} rows of another tenant are left, the table stays")
        self.rows(f"DROP TABLE IF EXISTS {qualified(step.relation)}")


class MariaDB:
    def __init__(self) -> None:
        self.connection = pymysql.connect(
            host=_env("MARIADB_HOST"),
            port=int(os.environ.get("MARIADB_PORT") or "3306"),
            user=_env("MARIADB_USER"),
            password=_env("MARIADB_PASSWORD"),
            charset="utf8mb4",
            autocommit=False,
        )

    def rows(self, sql: str) -> list[tuple[object, ...]]:
        with self.connection.cursor() as cursor:
            cursor.execute(sql)
            return list(cursor.fetchall())

    def tables(self) -> list[Table]:
        return _tables(
            self.rows(
                "SELECT c.table_schema, c.table_name, t.table_type, c.column_name, "
                "CONCAT(c.column_type, IF(c.is_nullable = 'YES', ' NULL', ' NOT NULL')) "
                "FROM information_schema.columns AS c INNER JOIN information_schema.tables AS t "
                "ON t.table_schema = c.table_schema AND t.table_name = c.table_name "
                f"WHERE c.table_schema NOT IN ({_excluded(MARIADB_SYSTEM_DATABASES)})"
            )
        )

    def foreign_keys(self) -> list[ForeignKey]:
        found = self.rows(
            "SELECT table_schema, table_name, constraint_name, column_name, "
            "referenced_table_schema, referenced_table_name, referenced_column_name "
            "FROM information_schema.key_column_usage WHERE referenced_table_name IS NOT NULL "
            "ORDER BY table_schema, table_name, constraint_name, ordinal_position"
        )
        keys: dict[tuple[str, str, str], tuple[list[str], str, list[str]]] = {}
        for schema, table, constraint, column, parent_schema, parent_table, parent_column in found:
            columns, _, parent_columns = keys.setdefault(
                (str(schema), str(table), str(constraint)), ([], f"{parent_schema}.{parent_table}", [])
            )
            columns.append(str(column))
            parent_columns.append(str(parent_column))
        return [
            ForeignKey(f"{schema}.{table}", tuple(columns), parent, tuple(parent_columns))
            for (schema, table, _), (columns, parent, parent_columns) in keys.items()
        ]

    def owned_tables(self, catalogue: Catalogue, tables: Sequence[Table], tenant: uuid.UUID) -> list[str]:
        """The names of the dataset tables of the tenant. Read before the delete removes the registry rows."""
        store = catalogue.mariadb
        return [
            str(name)
            for registry in dataset_registries(store, tables)
            for (name,) in self.rows(dataset_tables_query(store, registry, tenant))
        ]

    def changed(self, sql: str) -> int:
        """Rows the statement changed, in the open transaction."""
        with self.connection.cursor() as cursor:
            return cursor.execute(sql)

    def count(self, step: Step) -> int:
        return int(self.rows(f"SELECT COUNT(*) FROM {qualified(step.relation)} WHERE {step.where}")[0][0])

    def end_read(self) -> None:
        """End the open read. A count after it sees every row that another connection committed."""
        self.connection.rollback()

    def delete(self, steps: Sequence[Step]) -> list[Line]:
        """Every delete in one transaction: a failed statement leaves every row in place."""
        lines: list[Line] = []
        try:
            for step in steps:
                lines.append(Line(step, self.changed(f"DELETE FROM {qualified(step.relation)} WHERE {step.where}")))
            self.connection.commit()
        except BaseException:
            self.connection.rollback()
            raise
        return lines


def _env(name: str) -> str:
    value = os.environ.get(name)
    if not value:
        raise SystemExit(f"{name} must be set")
    return value


def _tenant_list(name: str) -> list[uuid.UUID]:
    try:
        return _TENANTS.validate_json(os.environ.get(name) or "[]")
    except ValidationError as error:
        problems = "; ".join(f"{'.'.join(map(str, e['loc']))}: {e['type']}" for e in error.errors(include_input=False))
        raise SystemExit(f"{name} must be a JSON list of tenant UUIDs ({problems})") from None


def _plan(catalogue: Catalogue, tenant: uuid.UUID, ch: ClickHouse, maria: MariaDB) -> tuple[list[Step], list[Step]]:
    maria_tables = maria.tables()
    owned = maria.owned_tables(catalogue, maria_tables, tenant)
    ch_plan = removing_owned_tables(clickhouse_steps(catalogue.clickhouse, ch.tables(), tenant), owned)
    maria_plan = mariadb_steps(catalogue.mariadb, maria_tables, maria.foreign_keys(), tenant)
    return ch_plan, maria_plan


class ClickHouseWrites(Protocol):
    def counts(self, steps: Sequence[Step]) -> dict[Step, int]: ...
    def run(self, step: Step) -> None: ...


class MariaDBWrites(Protocol):
    def count(self, step: Step) -> int: ...
    def end_read(self) -> None: ...
    def delete(self, steps: Sequence[Step]) -> list[Line]: ...


def _apply(
    ch: ClickHouseWrites, maria: MariaDBWrites, ch_lines: Sequence[Line], maria_lines: Sequence[Line]
) -> list[Line]:
    # INVARIANT: the dataset tables go before the MariaDB delete removes the registry rows that name them,
    # so a run that fails here finds them again on the next run.
    removes = [line for line in ch_lines if line.step.action is Action.REMOVE]
    for line in removes:
        ch.run(line.step)

    maria_deletes = [line.step for line in maria_lines if line.step.action is Action.DELETE]
    deleted = {line.step: line.rows for line in maria.delete(maria_deletes)}
    deleted.update({line.step: line.rows for line in removes})
    for line in ch_lines:
        if line.step.action in (Action.BLOCKER, Action.REMOVE):
            continue
        if line.rows > 0:
            ch.run(line.step)
        deleted[line.step] = line.rows

    for step, rows in _delete_late(ch, maria, ch_lines, maria_lines).items():
        deleted[step] += rows
    blockers = [line for line in [*maria_lines, *ch_lines] if line.step.action is Action.BLOCKER]
    return [*(Line(step, rows) for step, rows in deleted.items()), *blockers]


def _delete_late(
    ch: ClickHouseWrites, maria: MariaDBWrites, ch_lines: Sequence[Line], maria_lines: Sequence[Line]
) -> dict[Step, int]:
    """Rows of the tenant that a writer added after the first count, deleted. Fails when one stays."""
    # SAFETY: count every table again, also a table that was empty at the first count.
    # A MariaDB read keeps its REPEATABLE READ snapshot until it ends: end it before and after the counts.
    ch_deletes = [line.step for line in ch_lines if line.step.action is Action.DELETE]
    maria_deletes = [line.step for line in maria_lines if line.step.action is Action.DELETE]
    maria.end_read()
    late_maria = {step: rows for step in maria_deletes if (rows := maria.count(step)) > 0}
    late_ch = {step: rows for step, rows in ch.counts(ch_deletes).items() if rows > 0}
    maria.delete(list(late_maria))
    for step in late_ch:
        ch.run(step)

    left = [step.relation for step in late_maria if maria.count(step) > 0]
    maria.end_read()
    left += [step.relation for step, rows in ch.counts(list(late_ch)).items() if rows > 0]
    if left:
        raise RuntimeError(f"Rows of the tenant are still in the database after the delete: {', '.join(left)}")
    return late_maria | late_ch


def _apply_with_jobs(
    ch: ClickHouseWrites,
    maria: MariaDBWrites,
    ch_lines: Sequence[Line],
    maria_lines: Sequence[Line],
    remove_jobs: Callable[[], str],
    write: Callable[[str], None],
) -> None:
    """Delete the rows, then the jobs, then the rows that the jobs wrote while the delete waited for them."""
    # INVARIANT: the rows go first. insight-v3-core schedules the alert checks again from the rules in MariaDB.
    write(report(_apply(ch, maria, ch_lines, maria_lines), applied=True))
    write(remove_jobs())
    # SAFETY: a job that a worker held during the wait can write rows of the tenant before it ends.
    write(late_report(_delete_late(ch, maria, ch_lines, maria_lines)))


def run(tenant: uuid.UUID, *, apply: bool, catalogue_path: Path, write: Callable[[str], None]) -> None:
    """Write each part of the report when it is done. Raises Refused when the delete may not run."""
    known = _tenant_list("INSIGHT_TENANTS")
    refused = refusal(tenant, known, _tenant_list("INSIGHT_SUSPENDED_TENANTS"))
    if refused:
        raise Refused(refused)

    ch = ClickHouse()
    maria = MariaDB()
    try:
        ch_plan, maria_plan = _plan(load(catalogue_path), tenant, ch, maria)
        ch_counts = ch.counts(ch_plan)
        ch_lines = [Line(step, ch_counts[step]) for step in ch_plan]
        maria_lines = [Line(step, maria.count(step)) for step in maria_plan]
        maria.connection.rollback()
        refused = mixed([*maria_lines, *ch_lines], known)
        if refused:
            raise Refused(refused)

        queues: dict[jobs.Store, jobs.Queues] = {
            store: jobs.BullQueues(connection) for store, connection in jobs.connections().items()
        }
        skipped = [store for store in jobs.Store if store not in queues]
        # SAFETY: read Redis before the first delete, so an unreachable Redis changes nothing.
        found = jobs.plan(tenant, queues)
        if not apply:
            write(report([*maria_lines, *ch_lines], applied=False))
            write(jobs.report(found, skipped, applied=False))
            write("Dry run: nothing was deleted. Run again with --apply to delete.")
            return

        _apply_with_jobs(
            ch,
            maria,
            ch_lines,
            maria_lines,
            lambda: jobs.report(jobs.apply(tenant, queues), skipped, applied=True),
            write,
        )
    finally:
        maria.connection.close()


def _print(text: str) -> None:
    sys.stdout.write(text + "\n")
    sys.stdout.flush()


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--tenant", required=True, type=uuid.UUID, help="the tenant UUID")
    parser.add_argument("--apply", action="store_true", help="delete; without it the run only counts")
    parser.add_argument("--catalogue", type=Path, default=CATALOGUE_PATH, help=argparse.SUPPRESS)
    args = parser.parse_args(argv)

    try:
        run(args.tenant, apply=args.apply, catalogue_path=args.catalogue, write=_print)
    except Refused as refused:
        sys.stderr.write(f"Refused: {refused}\nNothing was changed.\n")
        return EXIT_REFUSED
    except PlanError as error:
        sys.stderr.write(f"Refused: {error}\nNothing was changed.\n")
        return EXIT_REFUSED
    except (RuntimeError, pymysql.MySQLError, redis.RedisError) as error:
        sys.stderr.write(f"Tenant delete failed: {error}\n")
        return EXIT_FAILED
    return 0


if __name__ == "__main__":
    sys.exit(main())
