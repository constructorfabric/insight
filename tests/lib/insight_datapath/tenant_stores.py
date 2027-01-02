"""The tenant store catalogue (`src/ingestion/scripts/tenant_stores.py`) and the
relations a live server reports, for the guard in `tests/datapath/meta/test_tenant_stores.py`.
"""

from __future__ import annotations

import sys
from collections.abc import Iterable, Sequence
from pathlib import Path

from insight_datapath import clickhouse as ch
from insight_datapath import mariadb
from insight_datapath.instance import InstanceConfig

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "src/ingestion/scripts"))

from tenant_stores import (  # type: ignore[import-not-found]
    CATALOGUE_PATH,
    TENANT_COLUMN_NAMES,
    Catalogue,
    Entry,
    Relation,
    Standard,
    Store,
    StoreClass,
    entry_for,
    has_standard_column,
    load,
    violations,
)

__all__ = [
    "CATALOGUE_PATH",
    "CLICKHOUSE_SYSTEM_DATABASES",
    "MARIADB_SYSTEM_DATABASES",
    "TENANT_COLUMN_NAMES",
    "Catalogue",
    "Entry",
    "Relation",
    "Standard",
    "Store",
    "StoreClass",
    "clickhouse_databases",
    "clickhouse_relations",
    "entry_for",
    "has_standard_column",
    "load",
    "mariadb_databases",
    "mariadb_relations",
    "violations",
]

CLICKHOUSE_SYSTEM_DATABASES = ("system", "INFORMATION_SCHEMA", "information_schema")
MARIADB_SYSTEM_DATABASES = ("mysql", "information_schema", "performance_schema", "sys")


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
