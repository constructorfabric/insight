#!/usr/bin/env python3
"""Each tenant that holds a sync CronWorkflow or a schedule row of this install.

Stdin:  the tenant label of each sync CronWorkflow, one a line.
Stdout: each tenant once, in the canonical form, sorted. A value that is not a
        tenant id is left out.
Exit:   0, or 1 when the schedules database could not be read. The tenants of
        the CronWorkflows are printed in both cases.
"""

from __future__ import annotations

import os
import sys
from collections.abc import Mapping
from uuid import UUID

import pymysql
from schedule_database import connect
from tenant_id import canonical


def schedule_tenants(env: Mapping[str, str]) -> set[str]:
    if not any(key.startswith("CONNECTOR_SCHEDULES_DB_") for key in env):
        return set()
    with connect(env) as connection, connection.cursor() as cursor:
        cursor.execute("SELECT DISTINCT insight_tenant_id FROM connector_schedules")
        return {str(UUID(bytes=bytes(row[0]))) for row in cursor.fetchall()}


def main() -> int:
    tenants = {canonical(line.strip()) for line in sys.stdin}
    code = 0
    try:
        tenants |= schedule_tenants(os.environ)
    except (KeyError, OSError, ValueError, pymysql.MySQLError) as error:
        print(f"The read of the tenants of the schedule rows failed: {type(error).__name__}", file=sys.stderr)
        code = 1
    for tenant in sorted(tenant for tenant in tenants if tenant):
        print(tenant)
    return code


if __name__ == "__main__":
    sys.exit(main())
