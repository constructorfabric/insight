"""Count the failing rows of a data-quality check per tenant.

dbt keeps the failing rows of a check in its `store_failures` relation under
`dbt_test__audit`. A relation with an `insight_tenant_id` column splits by
tenant; one without it cannot, and the caller reports the install tenant.
"""

from __future__ import annotations

import os
import re
import urllib.parse
import urllib.request
from collections.abc import Callable
from dataclasses import dataclass
from typing import Protocol

TENANT_COLUMN = "insight_tenant_id"
TIMEOUT_SECS = 60

_RELATION = re.compile(r"^`?(?P<database>[A-Za-z0-9_]+)`?\.`?(?P<table>[A-Za-z0-9_]+)`?$")


@dataclass(frozen=True)
class Connection:
    """The ClickHouse HTTP endpoint of the step."""

    host: str
    port: int
    user: str
    password: str
    secure: bool = False

    @classmethod
    def from_env(cls) -> Connection:
        """CLICKHOUSE_HOST/_PORT/_USER/_PASSWORD and CLICKHOUSE_PROTOCOL (https or http)."""
        return cls(
            host=os.environ["CLICKHOUSE_HOST"],
            port=int(os.environ["CLICKHOUSE_PORT"]),
            user=os.environ["CLICKHOUSE_USER"],
            password=os.environ["CLICKHOUSE_PASSWORD"],
            secure=(os.environ.get("CLICKHOUSE_PROTOCOL") or "http").strip().lower() == "https",
        )


class AuditReadError(Exception):
    """The audit relation of a check could not be read."""


class AuditReader(Protocol):
    def rows_by_tenant(self, relation: str) -> dict[str, int] | None:
        """Failing rows per tenant; None when the relation has no tenant column."""


def parse_relation(relation: str) -> tuple[str, str]:
    match = _RELATION.match(relation.strip())
    if not match:
        raise AuditReadError(f"the audit relation name is not database.table: {relation!r}")
    return match["database"], match["table"]


class HttpAuditReader:
    """Reads audit relations over the ClickHouse HTTP interface."""

    def __init__(self, connection: Connection, *, urlopen: Callable[..., object] = urllib.request.urlopen) -> None:
        scheme = "https" if connection.secure else "http"
        self._endpoint = f"{scheme}://{connection.host}:{connection.port}/"
        self._headers = {"X-ClickHouse-User": connection.user, "X-ClickHouse-Key": connection.password}
        self._urlopen = urlopen

    def rows_by_tenant(self, relation: str) -> dict[str, int] | None:
        database, table = parse_relation(relation)
        params = {"param_database": database, "param_table": table, "param_column": TENANT_COLUMN}

        found = self._query(
            "SELECT"
            " (SELECT count() FROM system.tables WHERE database = {database:String} AND name = {table:String}),"
            " (SELECT count() FROM system.columns"
            "  WHERE database = {database:String} AND table = {table:String} AND name = {column:String})"
            " FORMAT TSV",
            params,
        )
        table_count, _, column_count = found.strip().partition("\t")
        if table_count == "0":
            raise AuditReadError(f"the audit relation does not exist: {database}.{table}")
        if column_count == "0":
            return None

        body = self._query(
            f"SELECT ifNull(toString({TENANT_COLUMN}), ''), count() FROM `{database}`.`{table}` GROUP BY 1 FORMAT TSV",
            {},
        )
        counts: dict[str, int] = {}
        for line in body.splitlines():
            tenant, _, rows = line.partition("\t")
            if not rows.isdigit():
                raise AuditReadError("the audit relation read returned a line that is not tenant<TAB>count")
            counts[tenant] = int(rows)
        return counts

    def _query(self, sql: str, params: dict[str, str]) -> str:
        url = self._endpoint + ("?" + urllib.parse.urlencode(params) if params else "")
        request = urllib.request.Request(url, data=sql.encode("utf-8"), headers=self._headers, method="POST")
        try:
            with self._urlopen(request, timeout=TIMEOUT_SECS) as response:  # type: ignore[attr-defined]
                return response.read().decode("utf-8")
        except (OSError, ValueError) as error:
            raise AuditReadError(f"the audit relation read failed ({type(error).__name__})") from None
