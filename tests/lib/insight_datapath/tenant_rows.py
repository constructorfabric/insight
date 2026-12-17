"""One row of a given tenant in every ClickHouse and MariaDB table that holds tenant rows.

The tenant delete test seeds two tenants this way and counts their rows. A table holds
tenant rows when it has the standard tenant column, or a catalogue entry of class
tenant, builtin or child (`src/ingestion/config/tenant-stores.yaml`).
"""

from __future__ import annotations

import secrets
import uuid
from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field
from datetime import UTC, datetime

from insight_datapath import clickhouse as ch
from insight_datapath import mariadb
from insight_datapath import tenant_stores as ts
from insight_datapath.instance import InstanceConfig

CLICKHOUSE_VIEW_ENGINES = frozenset(
    {"View", "MaterializedView", "LiveView", "WindowView", "Dictionary"}
)
_HOLDS_ROWS = frozenset({ts.StoreClass.TENANT, ts.StoreClass.BUILTIN, ts.StoreClass.CHILD})


@dataclass(frozen=True)
class TenantTable:
    database: str
    table: str
    #: The tenant column, or None for a child that follows its parent.
    column: str | None
    column_type: str | None
    parent: str | None = None

    @property
    def name(self) -> str:
        return f"{self.database}.{self.table}"


def _tenant_tables(
    store: ts.Store, relations: Sequence[ts.Relation], stored: set[str]
) -> list[TenantTable]:
    found: list[TenantTable] = []
    for relation in relations:
        if relation.name not in stored:
            continue
        entry = ts.entry_for(store.exceptions, relation.database, relation.table)
        if entry is None and ts.has_standard_column(store.standard, relation):
            column = store.standard.column
            found.append(
                TenantTable(relation.database, relation.table, column, relation.columns[column])
            )
        elif entry is not None and entry.store in _HOLDS_ROWS:
            column_type = relation.columns.get(entry.column) if entry.column else None
            found.append(
                TenantTable(
                    relation.database, relation.table, entry.column, column_type, entry.parent
                )
            )
    return found


# ClickHouse


def clickhouse_tenant_tables(cfg: InstanceConfig, catalogue: ts.Catalogue) -> list[TenantTable]:
    stored = {
        f"{database}.{name}"
        for database, name, engine in ch.query(
            cfg, "SELECT database, name, engine FROM system.tables"
        )
        if engine not in CLICKHOUSE_VIEW_ENGINES
    }
    return _tenant_tables(catalogue.clickhouse, ts.clickhouse_relations(cfg), stored)


def _unwrap(column_type: str) -> str:
    for wrapper in ("LowCardinality(", "Nullable("):
        if column_type.startswith(wrapper) and column_type.endswith(")"):
            column_type = column_type[len(wrapper) : -1]
    return column_type


def _clickhouse_value(column_type: str) -> str | None:
    """An expression of a fresh value, or None to take the column default."""
    base = _unwrap(column_type)
    if base == "String":
        expression = "toString(generateUUIDv4())"
    elif base.startswith("FixedString("):
        expression = f"randomFixedString({base.removeprefix('FixedString(').removesuffix(')')})"
    elif base == "UUID":
        expression = "generateUUIDv4()"
    elif base.startswith(("Int", "UInt")):
        expression = "rand() % 100"
    elif base.startswith("Float"):
        expression = "rand() / 1000"
    elif base.startswith(("Date", "DateTime")):
        expression = "now()"
    else:
        return None
    return f"CAST({expression} AS {column_type})"


def insert_clickhouse_row(cfg: InstanceConfig, table: TenantTable, tenant: uuid.UUID) -> None:
    columns = ch.query(
        cfg,
        "SELECT name, type FROM system.columns "
        f"WHERE database = {ch.literal(table.database)} AND table = {ch.literal(table.table)} "
        "AND default_kind NOT IN ('MATERIALIZED', 'ALIAS', 'EPHEMERAL') ORDER BY position",
    )
    names: list[str] = []
    values: list[str] = []
    for name, column_type in columns:
        value = (
            f"CAST({ch.literal(str(tenant))} AS {column_type})"
            if name == table.column
            else _clickhouse_value(str(column_type))
        )
        if value is not None:
            names.append(f"`{name}`")
            values.append(value)
    ch.execute(
        cfg,
        f"INSERT INTO `{table.database}`.`{table.table}` ({', '.join(names)}) SELECT {', '.join(values)}",
    )


def clickhouse_count(cfg: InstanceConfig, table: TenantTable, tenant: uuid.UUID) -> int:
    assert table.column is not None
    rows = ch.query(
        cfg,
        f"SELECT count() FROM `{table.database}`.`{table.table}` "
        f"WHERE lower(toString(`{table.column}`)) = {ch.literal(str(tenant))}",
    )
    return int(rows[0][0])


# MariaDB


@dataclass(frozen=True)
class _Column:
    name: str
    data_type: str
    column_type: str
    nullable: bool
    has_default: bool
    generated: bool
    length: int | None


@dataclass
class MariaSeed:
    """Rows seeded per (table, tenant), so a child row can point at the parent row of its tenant."""

    rows: dict[tuple[str, uuid.UUID], dict[str, object]] = field(default_factory=dict)


def mariadb_tenant_tables(cfg: InstanceConfig, catalogue: ts.Catalogue) -> list[TenantTable]:
    stored = {
        f"{schema}.{name}"
        for schema, name in mariadb.query(
            cfg,
            "SELECT table_schema, table_name FROM information_schema.tables "
            "WHERE table_type IN ('BASE TABLE', 'SYSTEM VERSIONED')",
        )
    }
    return _tenant_tables(catalogue.mariadb, ts.mariadb_relations(cfg), stored)


def _foreign_keys(cfg: InstanceConfig, table: TenantTable) -> dict[str, tuple[str, str]]:
    """Column -> (parent table, parent column)."""
    rows = mariadb.query(
        cfg,
        "SELECT column_name, CONCAT(referenced_table_schema, '.', referenced_table_name), referenced_column_name "
        "FROM information_schema.key_column_usage "
        "WHERE table_schema = %s AND table_name = %s AND referenced_table_name IS NOT NULL",
        (table.database, table.table),
    )
    return {
        str(column): (str(parent), str(parent_column)) for column, parent, parent_column in rows
    }


def _columns(cfg: InstanceConfig, table: TenantTable) -> list[_Column]:
    rows = mariadb.query(
        cfg,
        "SELECT column_name, data_type, column_type, is_nullable, column_default, extra, character_maximum_length "
        "FROM information_schema.columns WHERE table_schema = %s AND table_name = %s ORDER BY ordinal_position",
        (table.database, table.table),
    )
    return [
        _Column(
            name=str(name),
            data_type=str(data_type).lower(),
            column_type=str(column_type).lower(),
            nullable=nullable == "YES",
            has_default=default is not None,
            generated="auto_increment" in str(extra) or "generated" in str(extra).lower(),
            length=int(length) if length is not None else None,
        )
        for name, data_type, column_type, nullable, default, extra, length in rows
    ]


#: Columns a CHECK constraint holds to the `<namespace>.<name>` shape.
_DOTTED = frozenset({"metric_key"})
#: JSON columns a CHECK constraint holds to an array.
_JSON_ARRAYS = frozenset({"crons"})


def _mariadb_value(column: _Column, now: datetime) -> object:
    kind = column.data_type
    if kind in ("binary", "varbinary"):
        return secrets.token_bytes(column.length or 16)
    if kind in ("char", "varchar"):
        word = "t" + secrets.token_hex(8)
        value = f"{word}.m{secrets.token_hex(8)}" if column.name in _DOTTED else word
        return value[: column.length or len(value)]
    if kind in ("text", "mediumtext", "longtext", "json"):
        return "[]" if column.name in _JSON_ARRAYS else "{}"
    if kind in ("tinyint", "smallint", "mediumint", "int", "bigint"):
        return 1 + secrets.randbelow(100) if kind != "tinyint" else 1
    if kind in ("decimal", "float", "double"):
        return 1
    if kind in ("datetime", "timestamp", "date"):
        return now
    if kind == "enum":
        return column.column_type.split("'")[1]
    raise AssertionError(f"no seed value for {column.name} of type {column.column_type}")


def _tenant_value(table: TenantTable, tenant: uuid.UUID) -> object:
    assert table.column_type is not None
    return tenant.bytes if table.column_type.startswith("binary") else str(tenant)


def insert_mariadb_row(
    cfg: InstanceConfig, table: TenantTable, tenant: uuid.UUID, seed: MariaSeed
) -> None:
    keys = _foreign_keys(cfg, table)
    now = datetime.now(UTC).replace(microsecond=0, tzinfo=None)
    row: dict[str, object] = {}
    for column in _columns(cfg, table):
        if column.generated:
            continue
        if column.name == table.column:
            row[column.name] = _tenant_value(table, tenant)
        elif column.name in keys:
            parent, parent_column = keys[column.name]
            parent_row = seed.rows.get((parent, tenant))
            if parent_row is None:
                assert column.nullable, (
                    f"{table.name}.{column.name}: parent {parent} has no seeded row"
                )
                continue
            row[column.name] = parent_row[parent_column]
        elif not column.has_default and not column.nullable:
            row[column.name] = _mariadb_value(column, now)

    names = ", ".join(f"`{name}`" for name in row)
    marks = ", ".join(["%s"] * len(row))
    mariadb.query(
        cfg,
        f"INSERT INTO `{table.database}`.`{table.table}` ({names}) VALUES ({marks})",
        list(row.values()),
    )
    seed.rows[(table.name, tenant)] = row


def parents_first(cfg: InstanceConfig, tables: Sequence[TenantTable]) -> list[TenantTable]:
    """Each table after every table it has a foreign key to, so its row can point at theirs."""
    by_name = {table.name: table for table in tables}
    needs = {
        name: {parent for parent, _ in _foreign_keys(cfg, table).values()}
        & (by_name.keys() - {name})
        for name, table in by_name.items()
    }
    ordered: list[TenantTable] = []
    while needs:
        ready = sorted(name for name, parents in needs.items() if not parents & needs.keys())
        assert ready, f"foreign keys form a cycle among {sorted(needs)}"
        ordered += [by_name[name] for name in ready]
        for name in ready:
            del needs[name]
    return ordered


def mariadb_counts(cfg: InstanceConfig, tables: Sequence[TenantTable]) -> Mapping[str, int]:
    """Rows per table, every tenant together: a child has no tenant of its own to count by."""
    return {
        table.name: int(
            mariadb.query(cfg, f"SELECT COUNT(*) FROM `{table.database}`.`{table.table}`")[0][0]
        )
        for table in tables
    }


def mariadb_count(cfg: InstanceConfig, table: TenantTable, tenant: uuid.UUID) -> int:
    assert table.column is not None
    condition = (
        f"`{table.column}` = %s"
        if (table.column_type or "").startswith("binary")
        else f"LOWER(`{table.column}`) = %s"
    )
    rows = mariadb.query(
        cfg,
        f"SELECT COUNT(*) FROM `{table.database}`.`{table.table}` WHERE {condition}",
        (_tenant_value(table, tenant),),
    )
    return int(rows[0][0])
