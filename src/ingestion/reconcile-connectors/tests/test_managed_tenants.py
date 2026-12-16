"""The tenants that a full tick visits although no Secret names them.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import io
from unittest.mock import MagicMock
from uuid import UUID

import managed_tenants
import pymysql
import pytest

CRON = "11111111-1111-4111-8111-111111111111"
ROW = UUID("22222222-2222-4222-8222-222222222222")
DATABASE = {f"CONNECTOR_SCHEDULES_DB_{key}": "example" for key in ("HOST", "USER", "PASSWORD", "NAME")}


def run(monkeypatch: pytest.MonkeyPatch, labels: str, env: dict[str, str]) -> tuple[int, list[str]]:
    stdout = io.StringIO()
    monkeypatch.setattr("sys.stdin", io.StringIO(labels))
    monkeypatch.setattr("sys.stdout", stdout)
    monkeypatch.setattr("os.environ", env)
    return managed_tenants.main(), stdout.getvalue().splitlines()


def test_the_tenants_of_cronworkflows_and_schedule_rows_are_printed_once(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch
) -> None:
    database.fetchall.return_value = [(ROW.bytes,)]

    code, tenants = run(monkeypatch, f"{CRON}\n{CRON.upper()}\n{ROW}\nnot-a-tenant\n\n", DATABASE)

    assert code == 0
    assert tenants == [CRON, str(ROW)]


def test_without_the_schedules_database_only_the_cronworkflows_count(monkeypatch: pytest.MonkeyPatch) -> None:
    code, tenants = run(monkeypatch, f"{CRON}\n", {})

    assert (code, tenants) == (0, [CRON])


def test_a_failed_read_of_the_schedule_rows_keeps_the_cronworkflow_tenants(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(pymysql, "connect", MagicMock(side_effect=pymysql.OperationalError("synthetic outage")))

    code, tenants = run(monkeypatch, f"{CRON}\n", DATABASE)

    assert (code, tenants) == (1, [CRON])
