"""One seeded dataset, written for one tenant and cloned in part to a second, built to gold.

The stand seed writes bronze for every gold family for `TENANT`. A clone gives
`OTHER_TENANT` the same rows with the same source, account and record ids, less a
fixed share of each table, so a join that reads the other tenant's rows changes the
result. Each tenant gets its own persons: the same email resolves to a different
person id per tenant, as the identity-resolution service does.
"""

from __future__ import annotations

import json
import os
import sys
from collections import Counter
from collections.abc import Iterable, Mapping
from dataclasses import dataclass
from datetime import UTC, datetime
from pathlib import Path

import yaml
from dbt.cli.main import dbtRunner
from dbt_common.events.base_types import EventMsg

INGESTION = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(INGESTION / "dbt/tests"))
sys.path.insert(0, str(INGESTION / "tools/seed"))

from insight_seed import silver  # noqa: E402
from two_tenants import DBT, OTHER_TENANT, TENANT, Warehouse  # noqa: E402

#: Connectors whose models feed no silver union, so the suite creates no bronze for them.
WITHOUT_SILVER = frozenset({"mock"})

#: Every connector the bootstrap creates bronze for, so every staging arm of a union exists.
CONNECTORS = tuple(
    sorted(
        set(yaml.safe_load((INGESTION / "scripts/bootstrap-db/connectors-config.yaml").read_text())["connectors"])
        - WITHOUT_SILVER
    )
)

#: The relations this suite compares: silver unions, the identity layer and gold.
DATABASES = ("silver", "identity", "insight")

#: Relations in `DATABASES` that hold no tenant by design. Every other relation must have `insight_tenant_id`.
TENANT_FREE: frozenset[str] = frozenset()

#: Operator decisions the seed writes for its tenant. The clone loads them for the other one.
CLONED_CONFIG = ("config.field_value_map", "config.field_value_defaults")

#: Holds the seeded rows while a tenant is built alone. Not one of the databases `reset` drops.
STASH = "two_tenant_stash"

#: The clone leaves out the rows whose `unique_key` hashes to 0 modulo this: about one in five.
LEFT_OUT_OF_CLONE = 5

# INVARIANT: the stand seed's own selection. It also builds the classes whose arms get no
# bronze from the seed, which gold reads and the deploy run leaves out.
SEED_SELECTION = (
    "tag:gold",
    "tag:identity:map",
    silver.IDENTITY_INPUTS_SELECT,
    silver.AI_INVOICE_SELECT,
    *silver.CI_CHAIN_SELECT,
    *silver.WIKI_CHAIN_SELECT,
    *silver.CRM_CHAIN_SELECT,
    *silver.COLLAB_CHAIN_SELECT,
    *silver.HR_CHAIN_SELECT,
    *silver.AI_CHAIN_SELECT,
    *silver.GIT_CHAIN_SELECT,
    *silver.TASK_CHAIN_SELECT,
)

PERSONS_BOUND_AT = "2026-01-01 00:00:00"
LEAD_EMAIL = "lead@example.com"
SEED_DAYS = "21"

# INVARIANT: every build measures gold to this one instant, so builds minutes apart agree.
# It is later than the seed's last day (yesterday UTC), so no seeded span starts after it.
REFERENCE_TIME = datetime.now(UTC).strftime("%Y-%m-%d %H:%M:%S")

# INVARIANT: columns stamped with the build clock (now(), now64(), today()). Two builds of
# the same bronze differ in them, so a comparison across builds leaves them out.
BUILD_CLOCK_COLUMNS = frozenset({"_version", "_synced_at", "_tracked_at", "collected_at", "recorded_at"})
BUILD_CLOCK_COLUMNS_OF = {
    "silver.class_focus_metrics": frozenset({"source_version"}),
    "silver.class_person_attribute_claims": frozenset({"observed_at", "unique_key"}),
    "insight.account_attribute_values": frozenset({"valid_from"}),
}


#: Columns a comparison leaves out, per relation; the key "*" applies to every relation.
type Ignored = Mapping[str, frozenset[str]] | None


@dataclass(frozen=True)
class Snapshot:
    """Each relation's rows per tenant, with tenant ids and person ids replaced by placeholders."""

    columns: Mapping[str, tuple[str, ...]]
    rows: Mapping[str, Mapping[str, Counter[tuple[str, ...]]]]
    #: Relations without `insight_tenant_id`. They are not read: their rows cannot be told apart by tenant.
    untenanted: frozenset[str]

    def of(self, tenant: str, *, ignore: Ignored = None) -> dict[str, Counter[tuple[str, ...]]]:
        """The tenant's rows per relation, without the build clock columns and the `ignore` ones."""
        return {relation: self._without(relation, tenant, ignore) for relation in self.rows}

    def compared_columns(self, relation: str, *, ignore: Ignored = None) -> tuple[str, ...]:
        dropped = (
            BUILD_CLOCK_COLUMNS
            | BUILD_CLOCK_COLUMNS_OF.get(relation, frozenset())
            | (ignore or {}).get("*", frozenset())
            | (ignore or {}).get(relation, frozenset())
        )
        return tuple(column for column in self.columns[relation] if column not in dropped)

    def _without(self, relation: str, tenant: str, ignore: Ignored) -> Counter[tuple[str, ...]]:
        kept = self.compared_columns(relation, ignore=ignore)
        positions = [self.columns[relation].index(column) for column in kept]
        projected: Counter[tuple[str, ...]] = Counter()
        for row, count in self.rows[relation].get(tenant, Counter()).items():
            projected[tuple(row[position] for position in positions)] += count
        return projected


def seed_first_tenant(case: Warehouse) -> None:
    """Write the stand seed's bronze for `TENANT` only, and keep a copy of it in `STASH`."""
    _printed(case, "run-operation", "create_task_config_tables")
    # INVARIANT: the seed's own second tenant is off. The clone writes OTHER_TENANT.
    os.environ.update(
        TENANT_DEFAULT_ID=TENANT, DEV_USER_EMAIL=LEAD_EMAIL, SEED_DAYS=SEED_DAYS, SEED_CROSS_TENANT_FIXTURE="0"
    )
    silver.generate_rows(case.client)
    case.client.command(f"DROP DATABASE IF EXISTS {STASH} SYNC")
    case.client.command(f"CREATE DATABASE {STASH}")
    for table in _seeded(case):
        case.client.command(
            f"CREATE TABLE {STASH}.`{table}` ENGINE = MergeTree ORDER BY tuple() AS SELECT * FROM {table}"
        )


def load(case: Warehouse, tenant: str) -> None:
    """Load the stashed seed: as it is for `TENANT`, or as the partial clone for `OTHER_TENANT`."""
    _printed(case, "run-operation", "create_task_config_tables")
    for table in _seeded(case):
        columns = case.client.query(
            "SELECT name, type FROM system.columns WHERE database = {db:String} AND table = {table:String}"
            " ORDER BY position",
            parameters={"db": STASH, "table": table},
        ).result_rows
        if tenant == TENANT:
            names = ", ".join(f"`{name}`" for name, _ in columns)
            case.client.command(f"INSERT INTO {table} ({names}) SELECT {names} FROM {STASH}.`{table}`")
            continue
        if table in CLONED_CONFIG:
            # INVARIANT: an operator load leaves unique_key to its DEFAULT, which keys it by tenant.
            kept = [(name, kind) for name, kind in columns if name not in ("unique_key", "_version")]
        else:
            kept = columns
        names = ", ".join(f"`{name}`" for name, _ in kept)
        projection = ", ".join(_cloned(name, kind) for name, kind in kept)
        case.client.command(
            # INVARIANT: filtered in a subquery. The projection's aliases shadow the columns in a WHERE.
            f"INSERT INTO {table} ({names}) SELECT {projection}"
            f" FROM (SELECT * FROM {STASH}.`{table}` WHERE cityHash64(unique_key) % {LEFT_OUT_OF_CLONE} != 0)"
        )


def _seeded(case: Warehouse) -> list[str]:
    return sorted({*case.tables, *CLONED_CONFIG})


def build(case: Warehouse, *, full_refresh: bool = False) -> None:
    """Build every model the bronze feeds, then bind people and build gold again, as the service does."""
    _build(case, " ".join(SEED_SELECTION), full_refresh=full_refresh)
    unbuildable = _printed(case, "run-operation", "list_unbuildable_models").split()
    _build(case, "*", "--exclude", *unbuildable, *SEED_SELECTION, full_refresh=full_refresh)
    resolve_persons(case)
    _build(case, "tag:gold")


def resolve_persons(case: Warehouse) -> None:
    """Bind each account with an email to one person per (tenant, email), as the persons-seed does.

    The row keeps that email in `value`, so a snapshot can name the person.
    """
    case.client.command(
        "INSERT INTO identity.identity_persons"
        " (id, value_type, insight_source_type, insight_source_id, insight_tenant_id, value, value_effective,"
        "  person_id, author_person_id, created_at, _synced_at)"
        " SELECT"
        "  sipHash64(insight_source_type, insight_source_id, account_id),"
        "  'id', insight_source_type, insight_source_id, toUUID(insight_tenant_id), email, account_id,"
        "  reinterpretAsUUID(sipHash128(insight_tenant_id, email)) AS person, person,"
        f"  toDateTime64('{PERSONS_BOUND_AT}', 6, 'UTC'), toDateTime64('{PERSONS_BOUND_AT}', 3, 'UTC')"
        " FROM ("
        "  SELECT toString(insight_tenant_id) AS insight_tenant_id, insight_source_type, insight_source_id,"
        "   lower(trimBoth(source_account_id)) AS account_id, min(lower(trimBoth(value))) AS email"
        "  FROM identity.identity_inputs FINAL"
        "  WHERE value_type = 'email' AND operation_type = 'UPSERT'"
        "   AND coalesce(value, '') != '' AND coalesce(source_account_id, '') != ''"
        "  GROUP BY insight_tenant_id, insight_source_type, insight_source_id, account_id"
        " )"
        " WHERE (insight_tenant_id, insight_source_type, insight_source_id, account_id) NOT IN"
        "  (SELECT toString(insight_tenant_id), insight_source_type, insight_source_id, value_effective"
        "   FROM identity.identity_persons)"
    )


def snapshot(case: Warehouse) -> Snapshot:
    """Read every compared relation, per tenant."""
    persons = _persons(case)
    names: dict[str, tuple[str, ...]] = {}
    rows: dict[str, dict[str, Counter[tuple[str, ...]]]] = {}
    relations = _relations(case)
    untenanted = frozenset(relation for relation, columns in relations.items() if "insight_tenant_id" not in columns)
    for relation, columns in relations.items():
        if relation in untenanted:
            continue
        names[relation] = tuple(column for column in columns if column != "insight_tenant_id")
        found: dict[str, Counter[tuple[str, ...]]] = {}
        for record in case.client.query(_select(case, relation, names[relation])).result_rows:
            tenant, *values = record
            found.setdefault(str(tenant), Counter())[
                placeholders(values, str(tenant), persons.get(str(tenant), {}))
            ] += 1
        rows[relation] = found
    return Snapshot(names, rows, untenanted)


def placeholders(values: Iterable[object], tenant: str, persons: Mapping[str, str]) -> tuple[str, ...]:
    """The row as text with its tenant id and person ids replaced, so two tenants' rows compare equal."""
    replaced = []
    for value in values:
        text = str(value).replace(tenant, "<tenant>")
        for person, email in persons.items():
            text = text.replace(person, f"<person {email}>")
        replaced.append(text)
    return tuple(replaced)


def _persons(case: Warehouse) -> dict[str, dict[str, str]]:
    """Each tenant's person ids with their email. A person id of another tenant keeps its raw value."""
    persons: dict[str, dict[str, str]] = {}
    for tenant, person, email in case.client.query(
        "SELECT DISTINCT toString(insight_tenant_id), toString(person_id), value FROM identity.identity_persons"
    ).result_rows:
        persons.setdefault(tenant, {})[person] = email
    return persons


def _relations(case: Warehouse) -> dict[str, list[str]]:
    found: dict[str, list[str]] = {}
    for database, table, column in case.client.query(
        "SELECT c.database, c.table, c.name FROM system.columns AS c"
        " INNER JOIN system.tables AS t ON t.database = c.database AND t.name = c.table"
        " WHERE c.database IN {databases:Array(String)} AND t.engine NOT IN ('MaterializedView')"
        " ORDER BY c.database, c.table, c.position",
        parameters={"databases": list(DATABASES)},
    ).result_rows:
        found.setdefault(f"{database}.{table}", []).append(column)
    return found


def _select(case: Warehouse, relation: str, columns: tuple[str, ...]) -> str:
    engine = case.client.query(
        "SELECT engine FROM system.tables WHERE database = {db:String} AND name = {table:String}",
        parameters=dict(zip(("db", "table"), relation.split("."), strict=True)),
    ).result_rows[0][0]
    final = " FINAL" if "Replacing" in engine else ""
    projection = ", ".join(f"toString(`{column}`)" for column in columns)
    return f"SELECT toString(insight_tenant_id), {projection} FROM {relation}{final}"


def _cloned(name: str, kind: str) -> str:
    if "UUID" in kind:
        return f"if(toString(`{name}`) = '{TENANT}', toUUID('{OTHER_TENANT}'), `{name}`) AS `{name}`"
    if "String" in kind and "Map" not in kind and "Array" not in kind:
        return f"replaceAll(`{name}`, '{TENANT}', '{OTHER_TENANT}') AS `{name}`"
    return f"`{name}`"


def _build(case: Warehouse, selector: str, *extra: str, full_refresh: bool = False) -> None:
    pinned = json.dumps({"reference_time": REFERENCE_TIME})
    built, log = case.build_status(selector, *extra, "--vars", pinned, full_refresh=full_refresh)
    assert built, log


def _printed(case: Warehouse, *args: str) -> str:
    printed: list[str] = []
    messages: list[str] = []

    def keep(event: EventMsg) -> None:
        messages.append(event.info.msg)
        if event.info.name == "PrintEvent":
            printed.append(event.info.msg)

    result = dbtRunner(callbacks=[keep]).invoke([*args, "--project-dir", str(DBT), "--profiles-dir", str(case.profile)])
    assert result.success, "\n".join(messages)[-10000:]
    return "\n".join(printed)
