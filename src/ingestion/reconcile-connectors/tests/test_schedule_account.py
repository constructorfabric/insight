from __future__ import annotations

import os
import re
import secrets
from pathlib import Path
from typing import TYPE_CHECKING
from unittest.mock import MagicMock, patch
from uuid import UUID

import connector_suspension as suspension
import provision_schedule_account as account
import pymysql
import pytest
from delete_connector_schedule import run
from schedule_database import connect
from schedule_lock import LOCK_TIMEOUT_ENV
from test_connector_schedule_client import ENV, TENANT

if TYPE_CHECKING:
    from pymysql.cursors import SSCursor

GENERATION = "00000000-0000-4000-8000-000000000001"
NEIGHBOUR = UUID("b0000000-0000-4000-8000-000000000002")
LOCK_WAIT_SECS = 2
LOCK_WAIT_ENV = {LOCK_TIMEOUT_ENV: str(LOCK_WAIT_SECS)}
ACCOUNT_ENV = {
    **ENV,
    "CONNECTOR_SCHEDULES_ACCOUNT_USER": "example_schedule",
    "CONNECTOR_SCHEDULES_ACCOUNT_PASSWORD": "synthetic-account-password",
}


def create_schedule_schema(cursor: SSCursor) -> None:
    migration = (
        Path(__file__).resolve().parents[4]
        / "src/backend/services/connectors/src/migration/m20261110_000001_connector_schedules.rs"
    )
    source = migration.read_text().split("async fn down", 1)[0]
    statements = re.findall(r'\.execute_unprepared\(\s*"([^"]+)"\s*,?\s*\)', source)
    assert len(statements) == 2
    history = migration.with_name("m20261124_000001_ingestion_history.rs").read_text().split("async fn down", 1)[0]
    statements.extend(re.findall(r'^            "([^"]+)",', history, re.MULTILINE))
    suspension = migration.with_name("m20261130_000001_connector_suspensions.rs").read_text()
    statements.extend(re.findall(r'\.execute_unprepared\(\s*"([^"]+)"\s*,?\s*\)', suspension))
    tenant = migration.with_name("m20261211_000001_connector_tenant.rs").read_text().split("async fn down", 1)[0]
    statements.extend(re.findall(r'^            "([^"]+)",', tenant, re.MULTILINE))
    for name in ("m20261217_000001_connector_settings_unapplied.rs", "m20261229_000001_connector_bundle_unapplied.rs"):
        mark = migration.with_name(name).read_text()
        statements.extend(re.findall(r'\.execute_unprepared\(\s*"([^"]+)"\s*,?\s*\)', mark))
    for statement in statements:
        cursor.execute(statement, None)


def test_provisioning_always_runs(database: MagicMock, monkeypatch: pytest.MonkeyPatch) -> None:
    for key, value in ACCOUNT_ENV.items():
        monkeypatch.setenv(key, value)
    database.__iter__.side_effect = lambda: iter([])
    assert account.main() == 0
    database.execute.assert_any_call(
        "CREATE USER %s@'%%' IDENTIFIED BY %s", ("example_schedule", "synthetic-account-password")
    )


def test_provisioning_failure_names_its_stage_and_exception_class(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    for key, value in ACCOUNT_ENV.items():
        monkeypatch.setenv(key, value)
    database.execute.side_effect = RuntimeError("synthetic-account-password")

    assert account.main() == 1
    captured = capsys.readouterr()
    assert captured.out == ""
    assert captured.err == "schedule account provisioning failed: RuntimeError\n"


def test_provisioning_restricts_schedule_and_suspension_writes(database: MagicMock) -> None:
    database.__iter__.side_effect = lambda: iter([])
    account.provision(ACCOUNT_ENV)
    calls = [call.args for call in database.execute.call_args_list]
    grants = [sql for sql, _ in calls if sql.startswith("GRANT")]
    assert set(grants) == account.table_grants("connectors", "`example_schedule_role`") | {
        "GRANT `example_schedule_role` TO %s@'%%'"
    }
    assert not any("manual_paused" in grant or "manual_revision" in grant for grant in grants)
    assert ("CREATE USER %s@'%%' IDENTIFIED BY %s", ("example_schedule", "synthetic-account-password")) in calls
    assert not any(sql.startswith(("ALTER", "REVOKE")) for sql, _ in calls)
    assert calls[-1] == ("SET DEFAULT ROLE `example_schedule_role` FOR %s@'%%'", ("example_schedule",))
    assert all("synthetic-account-password" not in sql for sql, _ in calls)


@pytest.mark.parametrize("key", ["CONNECTOR_SCHEDULES_ACCOUNT_USER", "CONNECTOR_SCHEDULES_DB_NAME"])
def test_provisioning_rejects_sql_identifiers(database: MagicMock, key: str) -> None:
    with pytest.raises(ValueError):
        account.provision({**ACCOUNT_ENV, key: "bad`identifier"})
    database.execute.assert_not_called()


@pytest.mark.skipif(
    os.environ.get("SCHEDULE_GRANTS_LIVE") != "1",
    reason="set SCHEDULE_GRANTS_LIVE=1 for a disposable MariaDB grant test",
)
def test_live_schedule_account_can_read_the_view_and_delete_one_schedule() -> None:
    suffix = secrets.token_hex(6)
    database = "schedule_test_" + suffix
    user = "schedule_test_" + suffix
    role = user + "_role"
    admin_env = dict(os.environ)
    admin_env["CONNECTOR_SCHEDULES_DB_NAME"] = "mysql"
    account_env = {
        **admin_env,
        "INSIGHT_TENANT_ID": str(TENANT),
        "CONNECTOR_SCHEDULES_DB_NAME": database,
        "CONNECTOR_SCHEDULES_ACCOUNT_USER": user,
        "CONNECTOR_SCHEDULES_ACCOUNT_PASSWORD": secrets.token_hex(24),
    }
    runtime = {
        **account_env,
        "CONNECTOR_SCHEDULES_DB_USER": user,
        "CONNECTOR_SCHEDULES_DB_PASSWORD": account_env["CONNECTOR_SCHEDULES_ACCOUNT_PASSWORD"],
    }
    runtime.pop("CONNECTOR_SCHEDULES_DB_USER_FILE", None)
    runtime.pop("CONNECTOR_SCHEDULES_DB_PASSWORD_FILE", None)
    with connect(admin_env) as admin, admin.cursor() as cursor:
        try:
            cursor.execute(  # nosemgrep: python.sqlalchemy.security.sqlalchemy-execute-raw-query.sqlalchemy-execute-raw-query -- names are generated by the test
                f"CREATE DATABASE `{database}`", None
            )
            cursor.execute(  # nosemgrep: python.sqlalchemy.security.sqlalchemy-execute-raw-query.sqlalchemy-execute-raw-query -- names are generated by the test
                f"USE `{database}`", None
            )
            create_schedule_schema(cursor)
            columns = "`insight_tenant_id`, `connector`, `source_id`, `legacy_paused`, `catalog_generation`"
            cursor.execute(  # nosemgrep: python.sqlalchemy.security.sqlalchemy-execute-raw-query.sqlalchemy-execute-raw-query -- names are generated by the test
                f"CREATE ROLE `{role}`", None
            )
            cursor.execute(  # nosemgrep: python.sqlalchemy.security.sqlalchemy-execute-raw-query.sqlalchemy-execute-raw-query -- names are generated by the test
                f"GRANT SELECT, INSERT ({columns}, `settings_unapplied`), UPDATE ({columns}, `settings_unapplied`) "
                f"ON `{database}`.`connector_suspensions` TO `{role}`",
                None,
            )
            account.provision(account_env)
            for view in account.TENANTLESS_VIEWS:
                cursor.execute(account.view_grant(database, view, f"`{role}`"), None)
            account.provision(account_env)
            with connect(runtime) as connection, connection.cursor() as narrow:
                narrow.execute(
                    "SELECT connector, source_id, revision, crons, resources FROM connector_schedule_requests_v3 "
                    "WHERE insight_tenant_id = %s",
                    (TENANT.bytes,),
                )
                assert list(narrow) == []
            for tenant, source in [(TENANT, "main"), (TENANT, "sibling"), (NEIGHBOUR, "main")]:
                cursor.execute(
                    "INSERT INTO connector_schedules (insight_tenant_id, connector, source_id, crons, revision, updated_by, updated_at) VALUES (%s, 'example', %s, '[]', 1, UNHEX(REPEAT('00',16)), UTC_TIMESTAMP(3))",
                    (tenant.bytes, source),
                )
            run(runtime, "example", "main")
            run(runtime, "example", "main")
            cursor.execute("SELECT insight_tenant_id, source_id FROM connector_schedules ORDER BY source_id")
            assert list(cursor) == [(NEIGHBOUR.bytes, "main"), (TENANT.bytes, "sibling")]
            cursor.execute(
                "INSERT INTO connector_cutover_pause (id, phase, generation) VALUES (1, 'catalog', %s)", (GENERATION,)
            )
            suspended_job = {"metadata": {"annotations": {}}, "spec": {"suspend": True}}
            with connect(runtime) as connection:
                for _ in range(2):
                    suspension.mark_catalog_ready(connection, TENANT.bytes, "example", "main", GENERATION)
                    suspension.remember_legacy(connection, TENANT.bytes, "example", "main", suspended_job)
                with patch.object(suspension, "instance_cronworkflows", return_value=[]):
                    for _ in range(2):
                        suspension.suspend_unapplied_settings(
                            connection, TENANT.bytes, str(TENANT), "example", "main", "example"
                        )
                    assert suspension.unapplied(connection, TENANT.bytes) == [("example", "main")]
                    parts = [suspension.Part(name, "main", "example") for name in ("example", "example-bundled")]
                    for mark in (True, False):
                        suspension.settle_bundles(connection, TENANT.bytes, str(TENANT), parts, "example")
                        bundled = suspension.read(connection, TENANT.bytes, "example-bundled", "main")
                        assert bundled.settings_unapplied is mark
                        assert bundled.technical, "the pause of the cutover stays"
                        suspension.lift_unapplied_settings(connection, TENANT.bytes, "example", "main")
                    assert suspension.unapplied(connection, TENANT.bytes) == []
            cursor.execute(
                "SELECT insight_tenant_id, connector, source_id, catalog_generation, legacy_paused, settings_unapplied "
                "FROM connector_suspensions"
            )
            assert sorted(cursor) == [
                (TENANT.bytes, "example", "main", GENERATION, 1, 0),
                (TENANT.bytes, "example-bundled", "main", None, 0, 0),
            ]
            forbidden = [
                "SELECT * FROM connector_schedules",
                "SELECT * FROM connector_schedule_requests_v1",
                "SELECT * FROM connector_schedule_requests_v2",
                "INSERT INTO connector_suspensions (connector, source_id, manual_paused) VALUES ('example', 'main', TRUE)",
                "UPDATE connector_suspensions SET manual_paused = TRUE",
                "INSERT INTO connector_schedule_requests_v1 VALUES ('example', 'main', 1, '[]')",
                "UPDATE connector_schedule_requests_v1 SET revision=2",
                "DELETE FROM connector_schedule_requests_v1",
                "UPDATE connector_schedules SET revision=2",
                "CREATE TABLE forbidden (id INT)",
                "ALTER TABLE connector_schedules ADD COLUMN forbidden INT",
                "DROP TABLE connector_schedules",
                "SELECT * FROM mysql.user",
            ]
            with connect(runtime) as connection, connection.cursor() as narrow:
                for sql in forbidden:
                    try:
                        narrow.execute(sql, None)
                    except pymysql.MySQLError as exc:
                        assert exc.args[0] in {1044, 1142, 1143}, sql
                    else:
                        pytest.fail(f"forbidden privilege accepted: {sql}")
        finally:
            cursor.execute("DROP USER IF EXISTS %s@'%%'", (user,))
            cursor.execute(  # nosemgrep: python.sqlalchemy.security.sqlalchemy-execute-raw-query.sqlalchemy-execute-raw-query -- names are generated by the test
                f"DROP ROLE IF EXISTS `{role}`", None
            )
            cursor.execute(  # nosemgrep: python.sqlalchemy.security.sqlalchemy-execute-raw-query.sqlalchemy-execute-raw-query -- names are generated by the test
                f"DROP DATABASE IF EXISTS `{database}`", None
            )
