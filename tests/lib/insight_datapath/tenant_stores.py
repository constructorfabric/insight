"""The tenant store catalogue, and the guard that keeps it equal to the databases.

A relation with the standard tenant column of its store needs no entry. The catalogue
(`src/ingestion/config/tenant-stores.yaml`) lists every other relation: the column that
marks its tenant, or the reason it has none.
"""

from __future__ import annotations

import fnmatch
from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from enum import StrEnum
from pathlib import Path
from typing import Self

import yaml
from pydantic import BaseModel, ConfigDict, Field, model_validator

from insight_datapath import clickhouse as ch
from insight_datapath import mariadb
from insight_datapath.instance import InstanceConfig

CATALOGUE_PATH = Path(__file__).resolve().parents[3] / "src/ingestion/config/tenant-stores.yaml"

#: Column names that mark a tenant. A relation the catalogue says has no tenant
#: column must not carry one of these.
TENANT_COLUMN_NAMES = frozenset({"insight_tenant_id", "tenant_id", "tenant"})

CLICKHOUSE_SYSTEM_DATABASES = ("system", "INFORMATION_SCHEMA", "information_schema")
MARIADB_SYSTEM_DATABASES = ("mysql", "information_schema", "performance_schema", "sys")


class StoreClass(StrEnum):
    TENANT = "tenant"
    BUILTIN = "builtin"
    CHILD = "child"
    INSTALL = "install"
    EXTERNAL = "external"
    BLOCKER = "blocker"
    TRANSIENT = "transient"


_WITH_COLUMN = frozenset({StoreClass.TENANT, StoreClass.BUILTIN})


class Entry(BaseModel):
    model_config = ConfigDict(frozen=True, extra="forbid", populate_by_name=True)

    database: str
    table: str
    store: StoreClass = Field(alias="class")
    column: str | None = None
    types: tuple[str, ...] = ()
    parent: str | None = None
    issue: int | None = None
    note: str | None = None

    @model_validator(mode="after")
    def _fields_fit_the_class(self) -> Self:
        has_column = self.column is not None and bool(self.types)
        if (self.store in _WITH_COLUMN) != has_column:
            raise ValueError(
                f"{self.name}: only tenant and builtin entries name a column and types"
            )
        if self.column is None and self.types:
            raise ValueError(f"{self.name}: types without a column")
        if (self.store is StoreClass.CHILD) != (self.parent is not None):
            raise ValueError(
                f"{self.name}: a child entry, and only a child entry, names its parent"
            )
        if self.store is StoreClass.BLOCKER and self.issue is None:
            raise ValueError(f"{self.name}: a blocker names the issue that removes it")
        return self

    @property
    def name(self) -> str:
        return f"{self.database}.{self.table}"

    @property
    def exact(self) -> bool:
        return not any(char in self.name for char in "*?[")

    def matches(self, database: str, table: str) -> bool:
        return fnmatch.fnmatchcase(database, self.database) and fnmatch.fnmatchcase(
            table, self.table
        )


class Standard(BaseModel):
    model_config = ConfigDict(frozen=True, extra="forbid")

    column: str
    types: tuple[str, ...]


class Store(BaseModel):
    model_config = ConfigDict(frozen=True, extra="forbid")

    standard: Standard
    exceptions: tuple[Entry, ...]


class Catalogue(BaseModel):
    model_config = ConfigDict(frozen=True, extra="forbid")

    clickhouse: Store
    mariadb: Store


def load(path: Path = CATALOGUE_PATH) -> Catalogue:
    return Catalogue.model_validate(yaml.safe_load(path.read_text(encoding="utf-8")))


@dataclass(frozen=True)
class Relation:
    database: str
    table: str
    #: Column name to the type the server reports for it.
    columns: Mapping[str, str]

    @property
    def name(self) -> str:
        return f"{self.database}.{self.table}"


def entry_for(entries: Sequence[Entry], database: str, table: str) -> Entry | None:
    """The first entry that matches: an exact entry is listed before the pattern it narrows."""
    return next((entry for entry in entries if entry.matches(database, table)), None)


def _unlisted_violations(standard: Standard, relation: Relation) -> list[str]:
    found = relation.columns.get(standard.column)
    if found is None:
        return [f"{relation.name}: no {standard.column} and no catalogue entry"]
    if found not in standard.types:
        return [
            f"{relation.name}: {standard.column} is {found}, not {list(standard.types)}, "
            "and no catalogue entry"
        ]
    return []


def _relation_violations(store: Store, relation: Relation) -> list[str]:
    entry = entry_for(store.exceptions, relation.database, relation.table)
    if entry is None:
        return _unlisted_violations(store.standard, relation)

    if entry.exact and not _unlisted_violations(store.standard, relation):
        return [f"{relation.name}: has the standard tenant column, delete its catalogue entry"]

    if entry.column is not None:
        found = relation.columns.get(entry.column)
        if found is None:
            return [
                f"{relation.name}: catalogued as {entry.store} by {entry.column}, no such column"
            ]
        if found not in entry.types:
            return [
                f"{relation.name}: {entry.column} is {found}, catalogue allows {list(entry.types)}"
            ]
        return []

    stray = sorted(TENANT_COLUMN_NAMES & relation.columns.keys())
    if entry.store is not StoreClass.TRANSIENT and stray:
        return [f"{relation.name}: catalogued as {entry.store}, but has tenant column {stray}"]
    return []


def violations(store: Store, relations: Iterable[Relation], databases: Iterable[str]) -> list[str]:
    """Why the catalogue and the relations a server reports disagree; empty when they agree.

    An exact entry for an absent relation counts only when its database exists, so
    a server without an optional database does not fail the catalogue.
    """
    seen = list(relations)
    problems = [problem for relation in seen for problem in _relation_violations(store, relation)]

    present = {relation.name for relation in seen}
    existing = set(databases)
    problems += [
        f"{entry.name}: catalogued, but the server has no such relation"
        for entry in store.exceptions
        if entry.exact and entry.database in existing and entry.name not in present
    ]
    return sorted(problems)


def _group(rows: Iterable[Sequence[object]]) -> list[Relation]:
    columns: dict[tuple[str, str], dict[str, str]] = {}
    for database, table, column, column_type in rows:
        columns.setdefault((str(database), str(table)), {})[str(column)] = str(column_type)
    return [Relation(database, table, cols) for (database, table), cols in sorted(columns.items())]


def _excluded(names: Sequence[str]) -> str:
    return ", ".join(ch.literal(name) for name in names)


def clickhouse_databases(cfg: InstanceConfig) -> list[str]:
    rows = ch.query(
        cfg,
        f"SELECT name FROM system.databases WHERE name NOT IN ({_excluded(CLICKHOUSE_SYSTEM_DATABASES)})",
    )
    return [str(row[0]) for row in rows]


def clickhouse_relations(cfg: InstanceConfig) -> list[Relation]:
    rows = ch.query(
        cfg,
        "SELECT database, table, name, type FROM system.columns "
        f"WHERE database NOT IN ({_excluded(CLICKHOUSE_SYSTEM_DATABASES)})",
    )
    return _group(rows)


def mariadb_databases(cfg: InstanceConfig) -> list[str]:
    rows = mariadb.query(
        cfg,
        "SELECT schema_name FROM information_schema.schemata "
        f"WHERE schema_name NOT IN ({_excluded(MARIADB_SYSTEM_DATABASES)})",
    )
    return [str(row[0]) for row in rows]


def mariadb_relations(cfg: InstanceConfig) -> list[Relation]:
    """MariaDB has no Nullable type, so the type names its nullability: `binary(16) NULL`."""
    rows = mariadb.query(
        cfg,
        "SELECT table_schema, table_name, column_name, "
        "CONCAT(column_type, IF(is_nullable = 'YES', ' NULL', ' NOT NULL')) "
        "FROM information_schema.columns "
        f"WHERE table_schema NOT IN ({_excluded(MARIADB_SYSTEM_DATABASES)})",
    )
    return _group(rows)
