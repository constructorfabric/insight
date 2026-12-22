"""What a tenant delete does to each relation, without a connection.

`tenant_delete.py` reads the relations from the servers, asks this module for the
steps, counts and runs them. The catalogue (`tenant_stores.py`) decides the class of
each relation; a relation the catalogue cannot place stops the delete.
"""

from __future__ import annotations

import uuid
from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from enum import StrEnum

from tenant_stores import Entry, Relation, Store, StoreClass, entry_for, has_standard_column

#: ClickHouse engines that store no rows of their own.
CLICKHOUSE_VIEW_ENGINES = frozenset({"View", "MaterializedView", "LiveView", "WindowView", "Dictionary"})
MARIADB_BASE_TABLE_TYPES = frozenset({"BASE TABLE", "SYSTEM VERSIONED"})


class Server(StrEnum):
    CLICKHOUSE = "clickhouse"
    MARIADB = "mariadb"


class Action(StrEnum):
    DELETE = "delete"
    DROP = "drop"
    BLOCKER = "blocker"


class PlanError(Exception):
    """A relation the delete cannot handle. Nothing was changed."""


@dataclass(frozen=True)
class Table:
    relation: Relation
    #: The ClickHouse engine, or the MariaDB table_type.
    kind: str

    @property
    def name(self) -> str:
        return self.relation.name


@dataclass(frozen=True)
class ForeignKey:
    table: str
    columns: tuple[str, ...]
    parent: str
    parent_columns: tuple[str, ...]


@dataclass(frozen=True)
class Step:
    server: Server
    relation: str
    action: Action
    #: The SQL condition that selects the rows of the tenant. `1` for drop and blocker.
    #: SAFETY: built only from backtick-quoted names the server reported and a parsed uuid.UUID.
    where: str
    issue: int | None = None


@dataclass(frozen=True)
class Line:
    step: Step
    rows: int


def refusal(tenant: uuid.UUID, known: Sequence[uuid.UUID], suspended: Sequence[uuid.UUID]) -> str | None:
    """Why the chart does not allow a delete of `tenant`, or None."""
    if tenant not in known:
        return f"Tenant {tenant} is not in the chart. Known tenants: {', '.join(map(str, known)) or 'none'}."
    if len(set(known)) > 1:
        return (
            f"The install has {len(set(known))} tenants. A tenant delete is refused in a multi-tenant install: "
            "insight_datasets and presentation hold tenant data without a tenant column (#4379, #4390), "
            "so the delete cannot separate the tenants."
        )
    if tenant not in suspended:
        return (
            f"Tenant {tenant} is not suspended. Set suspended: true on the tenant in the chart, "
            "deploy, and run the delete again."
        )
    return None


def _ident(name: str) -> str:
    return "`" + name.replace("`", "``") + "`"


def qualified(relation: str) -> str:
    database, _, table = relation.partition(".")
    return f"{_ident(database)}.{_ident(table)}"


def _unwrap(column_type: str) -> str:
    for wrapper in ("LowCardinality(", "Nullable("):
        if column_type.startswith(wrapper) and column_type.endswith(")"):
            column_type = column_type[len(wrapper) : -1]
    return column_type


def clickhouse_condition(column: str, column_type: str, tenant: uuid.UUID) -> str:
    base = _unwrap(_unwrap(column_type))
    if base == "UUID":
        return f"{_ident(column)} = toUUID('{tenant}')"
    if base == "String" or base.startswith("FixedString("):
        return f"lower({_ident(column)}) = '{tenant}'"
    raise PlanError(f"tenant column {column} is {column_type}: the delete cannot compare it")


def mariadb_condition(column: str, column_type: str, tenant: uuid.UUID) -> str:
    base = column_type.split(" ")[0].lower()
    if base == "binary(16)":
        return f"{_ident(column)} = UNHEX('{tenant.hex}')"
    if base.startswith(("varchar(", "char(")):
        return f"LOWER({_ident(column)}) = '{tenant}'"
    raise PlanError(f"tenant column {column} is {column_type}: the delete cannot compare it")


def _tenant_column(store: Store, entry: Entry | None, relation: Relation) -> tuple[str, str] | None:
    if entry is None:
        if not has_standard_column(store.standard, relation):
            raise PlanError(
                f"{relation.name}: no {store.standard.column} and no catalogue entry. "
                "Add the relation to src/ingestion/config/tenant-stores.yaml."
            )
        column = store.standard.column
        return column, relation.columns[column]
    if entry.column is None:
        return None
    found = relation.columns.get(entry.column)
    if found is None or found not in entry.types:
        raise PlanError(f"{relation.name}: catalogued tenant column {entry.column} is {found}, not {list(entry.types)}")
    return entry.column, found


def clickhouse_steps(store: Store, tables: Iterable[Table], tenant: uuid.UUID) -> list[Step]:
    steps: list[Step] = []
    for table in sorted(tables, key=lambda found: found.name):
        step = _clickhouse_step(store, table, tenant)
        if step is not None:
            steps.append(step)
    return steps


def _clickhouse_step(store: Store, table: Table, tenant: uuid.UUID) -> Step | None:
    relation = table.relation
    entry = entry_for(store.exceptions, relation.database, relation.table)
    stored = table.kind not in CLICKHOUSE_VIEW_ENGINES

    if entry is not None and entry.store is StoreClass.TRANSIENT:
        return Step(Server.CLICKHOUSE, relation.name, Action.DROP, "1")
    if entry is not None and entry.store is StoreClass.BLOCKER:
        return Step(Server.CLICKHOUSE, relation.name, Action.BLOCKER, "1", entry.issue) if stored else None
    if entry is not None and entry.store is StoreClass.CHILD:
        raise PlanError(f"{relation.name}: ClickHouse has no foreign keys, a child entry cannot apply")

    column = _tenant_column(store, entry, relation)
    if column is None or not stored:
        return None
    if not table.kind.endswith("MergeTree"):
        raise PlanError(f"{relation.name}: engine {table.kind} holds tenant rows and has no DELETE")
    return Step(Server.CLICKHOUSE, relation.name, Action.DELETE, clickhouse_condition(*column, tenant))


def mariadb_steps(
    store: Store, tables: Iterable[Table], foreign_keys: Sequence[ForeignKey], tenant: uuid.UUID
) -> list[Step]:
    """The steps in an order where no row is deleted before the rows that reference it.

    INVARIANT: every child row is deleted explicitly before its parent, so neither an
    ON DELETE CASCADE nor a RESTRICT key of another parent decides the result.
    """
    base = {table.name: table for table in tables if table.kind in MARIADB_BASE_TABLE_TYPES}
    conditions: dict[str, str] = {}
    steps: dict[str, Step] = {}
    for name in sorted(base):
        step = _mariadb_step(store, base, foreign_keys, tenant, name, conditions)
        if step is not None:
            steps[name] = step
    return _referencing_first(steps, foreign_keys)


def _mariadb_step(
    store: Store,
    base: Mapping[str, Table],
    foreign_keys: Sequence[ForeignKey],
    tenant: uuid.UUID,
    name: str,
    conditions: dict[str, str],
) -> Step | None:
    relation = base[name].relation
    entry = entry_for(store.exceptions, relation.database, relation.table)
    if entry is not None and entry.store is StoreClass.TRANSIENT:
        raise PlanError(f"{name}: the delete drops transient relations in ClickHouse only")
    if entry is not None and entry.store is StoreClass.BLOCKER:
        return Step(Server.MARIADB, name, Action.BLOCKER, "1", entry.issue)

    condition = _mariadb_condition_of(store, base, foreign_keys, tenant, name, conditions, ())
    if condition is None:
        return None
    return Step(Server.MARIADB, name, Action.DELETE, condition)


def _mariadb_condition_of(
    store: Store,
    base: Mapping[str, Table],
    foreign_keys: Sequence[ForeignKey],
    tenant: uuid.UUID,
    name: str,
    conditions: dict[str, str],
    path: tuple[str, ...],
) -> str | None:
    if name in conditions:
        return conditions[name]
    if name in path:
        raise PlanError(f"{' -> '.join((*path, name))}: the child entries form a cycle")
    table = base.get(name)
    if table is None:
        raise PlanError(f"{path[-1]}: parent {name} is not a base table")
    relation = table.relation
    entry = entry_for(store.exceptions, relation.database, relation.table)

    if entry is not None and entry.store is StoreClass.CHILD:
        parent = entry.parent or ""
        parent_condition = _mariadb_condition_of(store, base, foreign_keys, tenant, parent, conditions, (*path, name))
        if parent_condition is None:
            raise PlanError(f"{name}: parent {parent} has no tenant rows to follow")
        key = _key_to(foreign_keys, name, parent)
        condition = (
            f"({', '.join(map(_ident, key.columns))}) IN "
            f"(SELECT {', '.join(map(_ident, key.parent_columns))} FROM {qualified(parent)} "
            f"WHERE {parent_condition})"
        )
    else:
        column = _tenant_column(store, entry, relation)
        if column is None:
            return None
        condition = mariadb_condition(*column, tenant)

    conditions[name] = condition
    return condition


def _key_to(foreign_keys: Sequence[ForeignKey], table: str, parent: str) -> ForeignKey:
    keys = [key for key in foreign_keys if key.table == table and key.parent == parent]
    if len(keys) != 1:
        raise PlanError(f"{table}: catalogued as a child of {parent}, found {len(keys)} foreign keys to it, need 1")
    return keys[0]


def _referencing_first(steps: Mapping[str, Step], foreign_keys: Sequence[ForeignKey]) -> list[Step]:
    deleted = {name for name, step in steps.items() if step.action is Action.DELETE}
    referenced_by: dict[str, set[str]] = {name: set() for name in deleted}
    for key in foreign_keys:
        if key.table in deleted and key.parent in deleted and key.table != key.parent:
            referenced_by[key.parent].add(key.table)

    ordered: list[str] = []
    remaining = set(deleted)
    while remaining:
        ready = sorted(name for name in remaining if not referenced_by[name] & remaining)
        if not ready:
            raise PlanError(f"foreign keys form a cycle among {sorted(remaining)}")
        ordered += ready
        remaining -= set(ready)

    others = sorted(name for name in steps if name not in deleted)
    return [steps[name] for name in [*others, *ordered]]


def report(lines: Sequence[Line], *, applied: bool) -> str:
    verb = "deleted" if applied else "to delete"
    held = [line for line in lines if line.rows > 0 and line.step.action is not Action.BLOCKER]
    width = max((len(line.step.relation) for line in held), default=8)
    out = [f"{'server':<10}  {'relation':<{width}}  {'action':<6}  rows {verb}"]
    out += [
        f"{line.step.server:<10}  {line.step.relation:<{width}}  {line.step.action:<6}  {line.rows}" for line in held
    ]
    for server in Server:
        mine = [line for line in lines if line.step.server is server and line.step.action is not Action.BLOCKER]
        total = sum(line.rows for line in mine)
        out.append(f"{server}: {len(mine)} relations checked, {total} rows {verb}")
    kept = [line for line in lines if line.step.action is Action.BLOCKER and line.rows > 0]
    if kept:
        out.append("Kept: these relations have no tenant column. The delete does not change them:")
        out += [f"  {line.step.server}  {line.step.relation}: {line.rows} rows (#{line.step.issue})" for line in kept]
    if not applied:
        out.append("Dry run: nothing was deleted. Run again with --apply to delete.")
    return "\n".join(out)
