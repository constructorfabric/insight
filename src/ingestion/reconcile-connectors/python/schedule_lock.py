from __future__ import annotations

import argparse
import os
import sys
from collections.abc import Iterator, Mapping
from contextlib import contextmanager
from uuid import UUID

import pymysql
from read_connector_schedules import ScheduleReadError
from schedule_database import connect, install_tenant

MAX_LOCK_TIMEOUT_SECS = 60
LOCK_TIMEOUT_ENV = "RECONCILE_LOCK_TIMEOUT_SECS"


def lock_timeout_secs(env: Mapping[str, str]) -> int:
    value = env.get(LOCK_TIMEOUT_ENV)
    if value is None:
        return MAX_LOCK_TIMEOUT_SECS
    secs = int(value)
    if not 1 <= secs <= MAX_LOCK_TIMEOUT_SECS:
        raise ValueError(f"{LOCK_TIMEOUT_ENV} must be 1 to {MAX_LOCK_TIMEOUT_SECS}")
    return secs


PARENT_SESSION_ENV = "RECONCILE_INSTANCE_LOCK_SESSION"
BUSY_EXIT = 3


def instance_key(tenant: bytes, connector: str, source_id: str) -> str:
    # INVARIANT: the connectors service lock::key builds the same key.
    return f"{UUID(bytes=tenant)}/{connector}/{source_id}"


def object_key(name: str) -> str:
    return f"#{name}"


@contextmanager
def instance_lock(
    connection: pymysql.Connection,
    tenant: bytes,
    connector: str,
    source_id: str,
    parent_session: str | None = None,
    *,
    timeout_secs: int,
) -> Iterator[None]:
    key = instance_key(tenant, connector, source_id)
    if parent_session and _holder(connection, key) == parent_session:
        yield
        return
    with schedule_lock(connection, key, timeout_secs=timeout_secs):
        yield


@contextmanager
def cutover_lock(connection: pymysql.Connection, *, timeout_secs: int) -> Iterator[None]:
    with schedule_lock(connection, "#tenant-cutover", timeout_secs=timeout_secs):
        yield


def _holder(connection: pymysql.Connection, key: str) -> str:
    with connection.cursor() as cursor:
        cursor.execute("SELECT IS_USED_LOCK(SHA2(CONCAT(DATABASE(), '/', %s), 256))", (key,))
        return str(cursor.fetchall()[0][0])


@contextmanager
def schedule_lock(connection: pymysql.Connection, key: str, *, timeout_secs: int) -> Iterator[None]:
    with connection.cursor() as cursor:
        cursor.execute("SELECT GET_LOCK(SHA2(CONCAT(DATABASE(), '/', %s), 256), %s)", (key, timeout_secs))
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


def hold(env: Mapping[str, str], key: str) -> int:
    """Hold the lock of <key> until stdin ends. Prints `held <session>` or `busy`."""
    timeout_secs = lock_timeout_secs(env)
    with connect(env, lock_timeout_secs=timeout_secs) as connection:
        try:
            with schedule_lock(connection, key, timeout_secs=timeout_secs):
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
    held = parser.add_mutually_exclusive_group(required=True)
    held.add_argument("--connector")
    held.add_argument("--object")
    parser.add_argument("--source-id")
    args = parser.parse_args()
    if args.connector is not None and args.source_id is None:
        parser.error("--connector requires --source-id")
    try:
        if args.object is not None:
            return hold(os.environ, object_key(args.object))
        return hold(os.environ, instance_key(install_tenant(os.environ), args.connector, args.source_id))
    except (KeyError, OSError, ValueError, pymysql.MySQLError) as error:
        print(f"The instance lock lease failed: {type(error).__name__}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
