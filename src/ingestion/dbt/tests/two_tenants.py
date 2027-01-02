"""A disposable warehouse for the two-tenant transform suites.

Each suite writes the same bronze rows (same source id, same native ids, same
emails) for two tenants with different values, builds staging -> silver -> gold
in-process with dbt, and asserts that each tenant reads back only its own values.

Bronze comes from the connectors' own catalogues through destination-clickhouse
(`bronze.py`), the one creator a deployment has.
"""

from __future__ import annotations

import os
import re
import sys
from collections.abc import Iterable, Mapping, Sequence
from datetime import UTC, datetime
from pathlib import Path
from uuid import uuid4

import clickhouse_connect
import yaml
from clickhouse_connect.driver.client import Client
from dbt.cli.main import dbtRunner

INGESTION = Path(__file__).resolve().parents[2]
DBT = INGESTION / "dbt"
sys.path.insert(0, str(DBT / "tests"))
sys.path.insert(0, str(INGESTION / "scripts"))

from bronze import create_bronze, replay_bronze  # noqa: E402
from dbt_profiles import Connection, build_profile  # noqa: E402
from removals import create_removals  # noqa: E402

# INVARIANT: canonical UUIDs (bronze_tenant() refuses others); OTHER_TENANT sorts first.
TENANT = "22222222-2222-4222-8222-222222222222"
OTHER_TENANT = "11111111-1111-4111-8111-111111111111"
TENANTS = (OTHER_TENANT, TENANT)
SOURCE = "synthetic-shared-source"
IDENTIFIER = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")

# INVARIANT: reset() drops these, so no incremental state carries over to the next case.
BUILT_DATABASES = ("staging", "silver", "identity", "config", "insight")


class Warehouse:
    def __init__(self, client: Client, profile: Path, bronze_databases: Sequence[str]) -> None:
        self.client = client
        self.profile = profile
        self.tables = {
            f"{database}.{name}"
            for database, name in client.query(
                "SELECT database, name FROM system.tables WHERE database IN {databases:Array(String)}",
                parameters={"databases": list(bronze_databases)},
            ).result_rows
        }

    def reset(self) -> None:
        for table in sorted(self.tables):
            self.client.command(f"TRUNCATE TABLE {table}")
        for database in BUILT_DATABASES:
            self.client.command(f"DROP DATABASE IF EXISTS {database} SYNC")
            self.client.command(f"CREATE DATABASE {database}")
        self.client.command("TRUNCATE TABLE ingestion_history.connector_removals")

    def build(self, selector: str, full_refresh: bool = False) -> None:
        success, log = self.build_status(selector, full_refresh=full_refresh)
        assert success, log

    def build_status(self, selector: str, *extra: str, full_refresh: bool = False) -> tuple[bool, str]:
        """Run the selector and say whether it built, with its log, instead of asserting it did."""
        messages: list[str] = []
        args = ["run", "--project-dir", str(DBT), "--profiles-dir", str(self.profile), "--quiet", "--select", selector]
        result = dbtRunner(callbacks=[lambda e: messages.append(e.info.msg)]).invoke(
            [*args, *(["--full-refresh"] if full_refresh else []), *extra]
        )
        return result.success, "\n".join(messages)[-10000:]

    def insert(
        self,
        table: str,
        tenant: str | None,
        row: Mapping[str, object],
        extracted: str = "2026-01-10T00:00:00",
        source: str = SOURCE,
    ) -> None:
        """Write one bronze row into `database.table` with Airbyte's columns filled in."""
        assert table in self.tables, f"no bronze table {table}"
        values = {
            "_airbyte_raw_id": str(uuid4()),
            "_airbyte_extracted_at": datetime.fromisoformat(extracted).replace(tzinfo=UTC),
            "_airbyte_meta": "{}",
            "_airbyte_generation_id": 0,
            "insight_tenant_id": tenant,
            "insight_source_id": source,
            **row,
        }
        self.client.insert(table, [list(values.values())], column_names=list(values))

    def insert_both(
        self, table: str, rows: Mapping[str, Mapping[str, object]], extracted: str = "2026-01-10T00:00:00"
    ) -> None:
        """Write one row per tenant: `rows` maps each tenant to its row."""
        for tenant, row in rows.items():
            self.insert(table, tenant, row, extracted)

    def set_removed(self, connector: str, removed: bool, version: int, source: str = SOURCE) -> None:
        """Record that reconcile removed the connector instance of `TENANT`, or that it took the record back."""
        self.client.command(
            "INSERT INTO ingestion_history.connector_removals"
            " VALUES ({tenant:String}, {connector:String}, {source:String}, {removed:Bool}, now64(3), NULL,"
            " {version:UInt64})",
            parameters={
                "tenant": TENANT,
                "connector": connector,
                "source": source,
                "removed": removed,
                "version": version,
            },
        )

    def track_earlier(self, snapshot: str, tenant: str) -> None:
        """Date a tenant's snapshot rows an hour back: a concurrent run tracked them, then committed late."""
        if not IDENTIFIER.fullmatch(snapshot):
            raise ValueError(f"not a table name: {snapshot!r}")
        self.client.command(
            f"ALTER TABLE staging.{snapshot} UPDATE _tracked_at = _tracked_at - INTERVAL 1 HOUR"
            " WHERE insight_tenant_id = {tenant:String} SETTINGS mutations_sync = 2",
            parameters={"tenant": tenant},
        )

    def rows(self, sql: str) -> list[dict[str, object]]:
        return list(self.client.query(sql).named_results())

    def by_tenant(self, sql: str) -> dict[str, list[dict[str, object]]]:
        """Rows of `sql` grouped by their `insight_tenant_id`, which the query must select."""
        found: dict[str, list[dict[str, object]]] = {tenant: [] for tenant in TENANTS}
        for row in self.rows(sql):
            found.setdefault(str(row.pop("insight_tenant_id")), []).append(row)
        return found


class TenantLeak(AssertionError):
    """One tenant lost its rows the way a known leak loses them; its case expects this through `xfail(raises=...)`."""


def assert_rows_or_leak(
    actual: Mapping[str, list[dict[str, object]]], expected: Mapping[str, list[dict[str, object]]], lost: str
) -> None:
    """Assert `expected`, but raise `TenantLeak` when the rows of the `lost` tenant alone are missing."""
    if expected[lost] and actual == {**expected, lost: []}:
        raise TenantLeak(f"the rows of tenant {lost} are missing")
    assert actual == expected, actual


def open_warehouse(connectors: Iterable[str], profile_dir: Path) -> Warehouse:
    """Create the connectors' bronze and a dbt profile in the disposable ClickHouse the environment names."""
    if os.environ.get("TRANSFORM_TEST_DISPOSABLE") != "yes":
        raise RuntimeError("Use only a disposable ClickHouse: this suite drops its staging, silver and gold")
    connection = Connection(
        host=os.environ["CLICKHOUSE_HOST"],
        port=int(os.environ["CLICKHOUSE_PORT"]),
        user=os.environ["CLICKHOUSE_USER"],
        password=os.environ["CLICKHOUSE_PASSWORD"],
        schema="default",
    )
    connectors = tuple(connectors)
    client = clickhouse_connect.get_client(
        host=connection.host, port=connection.port, username=connection.user, password=connection.password
    )
    if not replay_bronze(connectors, client):
        for connector in connectors:
            create_bronze(
                connector, port=connection.port, user=connection.user, password=connection.password, database="default"
            )
    (profile_dir / "profiles.yml").write_text(
        yaml.safe_dump(build_profile("test", connection, correlated_subqueries=False, threads=4))
    )
    create_removals(client.command)
    bronze = tuple(f"bronze_{connector.replace('-', '_')}" for connector in connectors)
    return Warehouse(client, profile_dir, bronze)
