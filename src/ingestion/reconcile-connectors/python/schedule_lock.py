from __future__ import annotations

import argparse
import os
import sys
from collections.abc import Iterator, Mapping
from contextlib import contextmanager
from typing import TYPE_CHECKING
from uuid import UUID

from read_connector_schedules import ScheduleReadError
from schedule_database import connect, install_tenant

if TYPE_CHECKING:
    import pymysql

LOCK_TIMEOUT_SECS = 60
#: The MariaDB session of the lease that a reconcile run holds (`hold`). Its
#: child processes run under that lock and must not wait for it.
PARENT_SESSION_ENV = "RECONCILE_INSTANCE_LOCK_SESSION"
BUSY_EXIT = 3


@contextmanager
def instance_lock(
    connection: pymysql.Connection, tenant: bytes, connector: str, source_id: str, parent_session: str | None = None
) -> Iterator[None]:
    # INVARIANT: the connectors service lock::key builds the same key.
    key = f"{UUID(bytes=tenant)}/{connector}/{source_id}"
    if parent_session and _holder(connection, key) == parent_session:
        yield
        return
    with schedule_lock(connection, key):
        yield


@contextmanager
def cutover_lock(connection: pymysql.Connection) -> Iterator[None]:
    with schedule_lock(connection, "#tenant-cutover"):
        yield


def _holder(connection: pymysql.Connection, key: str) -> str:
    with connection.cursor() as cursor:
        cursor.execute("SELECT IS_USED_LOCK(SHA2(CONCAT(DATABASE(), '/', %s), 256))", (key,))
        return str(cursor.fetchall()[0][0])


@contextmanager
def schedule_lock(connection: pymysql.Connection, key: str) -> Iterator[None]:
    with connection.cursor() as cursor:
        cursor.execute("SELECT GET_LOCK(SHA2(CONCAT(DATABASE(), '/', %s), 256), %s)", (key, LOCK_TIMEOUT_SECS))
        if cursor.fetchall() != [(1,)]:
            raise ScheduleReadError("schedule instance lock is busy")
        try:
            yield
        finally:
            try:
                cursor.execute("SELECT RELEASE_LOCK(SHA2(CONCAT(DATABASE(), '/', %s), 256))", (key,))
                if cursor.fetchall() != [(1,)]:
                    raise ScheduleReadError("schedule instance lock could not be released")
            except Exception as error:
                print(f"schedule lock release failed: {type(error).__name__}", file=sys.stderr)


def hold(env: Mapping[str, str], connector: str, source_id: str) -> int:
    """Hold the instance lock until stdin ends. Prints `held <session>` or `busy`."""
    with connect(env, lock_timeout_secs=LOCK_TIMEOUT_SECS) as connection:
        try:
            with instance_lock(connection, install_tenant(env), connector, source_id):
                with connection.cursor() as cursor:
                    cursor.execute("SELECT CONNECTION_ID()")
                    session = cursor.fetchall()[0][0]
                print(f"held {session}", flush=True)
                sys.stdin.read()
        except ScheduleReadError:
            print("busy", flush=True)
            return BUSY_EXIT
    return 0


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("command", choices=("hold",))
    parser.add_argument("--connector", required=True)
    parser.add_argument("--source-id", required=True)
    args = parser.parse_args()
    try:
        return hold(os.environ, args.connector, args.source_id)
    except Exception as error:
        print(f"The instance lock lease failed: {type(error).__name__}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
