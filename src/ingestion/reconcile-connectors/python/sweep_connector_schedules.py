from __future__ import annotations

import argparse
import os
import sys
from collections.abc import Mapping
from pathlib import Path

from delete_connector_schedule import run as delete
from read_connector_schedules import ScheduleReadError
from schedule_database import connect, install_tenant

EMPTY_LISTING = (
    "The connector Secret listing is empty, but it held a Secret at the start of this tick. "
    "This pass deletes no schedule."
)


def secret_instances(secrets_tsv: str, tenant: str) -> set[tuple[str, str]]:
    instances = set()
    for line in secrets_tsv.splitlines():
        fields = line.split("\t")
        if len(fields) >= 5 and fields[0] and fields[2] and fields[4] == tenant:
            instances.add((fields[0], fields[1]))
    return instances


def connectors_without_tenant(secrets_tsv: str) -> set[str]:
    fields = (line.split("\t") for line in secrets_tsv.splitlines())
    return {each[0] for each in fields if len(each) >= 5 and each[0] and not each[4]}


def run(env: Mapping[str, str], secrets_tsv: str, connector: str = "") -> int:
    if not any(key.startswith("CONNECTOR_SCHEDULES_DB_") for key in env):
        return 0
    # SAFETY: a tenant pass runs only when the listing of the tick held a Secret,
    # so an empty listing here is a failed read, not the removal of every instance.
    if not any(len(fields) >= 3 and fields[2] for fields in (line.split("\t") for line in secrets_tsv.splitlines())):
        print(EMPTY_LISTING, file=sys.stderr)
        return 1
    configured = secret_instances(secrets_tsv, env.get("INSIGHT_TENANT_ID", ""))
    kept = connectors_without_tenant(secrets_tsv)
    with connect(env) as connection, connection.cursor() as cursor:
        if connector:
            cursor.execute(
                "SELECT connector, source_id FROM connector_schedules WHERE insight_tenant_id = %s AND connector = %s",
                (install_tenant(env), connector),
            )
        else:
            cursor.execute(
                "SELECT connector, source_id FROM connector_schedules WHERE insight_tenant_id = %s",
                (install_tenant(env),),
            )
        rows = cursor.fetchall()
    failures = 0
    for name, source_id in rows:
        if (name, source_id) in configured or name in kept:
            continue
        try:
            delete(env, name, source_id)
        except Exception as error:
            reason = str(error) if isinstance(error, ScheduleReadError) else type(error).__name__
            print(f"schedule orphan delete failed for {name}/{source_id}: {reason}", file=sys.stderr)
            failures += 1
    return failures


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("secrets", type=Path)
    parser.add_argument("--connector", default="")
    args = parser.parse_args()
    try:
        failures = run(os.environ, args.secrets.read_text(encoding="utf-8"), args.connector)
    except Exception as error:
        print(f"schedule orphan sweep failed: {type(error).__name__}", file=sys.stderr)
        failures = 1
    print(failures)
    return 0


if __name__ == "__main__":
    sys.exit(main())
