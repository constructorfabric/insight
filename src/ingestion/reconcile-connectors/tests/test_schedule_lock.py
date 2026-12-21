from __future__ import annotations

import io
from unittest.mock import MagicMock
from uuid import UUID

import pytest
import read_connector_schedules
import schedule_lock
import sweep_connector_schedules
from schedule_lock import instance_lock


def test_instance_lock_key_names_the_tenant_as_the_connectors_service_does() -> None:
    connection = MagicMock()
    cursor = connection.cursor.return_value.__enter__.return_value
    cursor.fetchall.return_value = [(1,)]
    with instance_lock(
        connection, UUID("11111111-1111-4111-8111-111111111111").bytes, "example", "main", timeout_secs=60
    ):
        pass
    keys = [call.args[1][0] for call in cursor.execute.call_args_list]
    assert keys == ["11111111-1111-4111-8111-111111111111/example/main"] * 2, keys


TENANT = UUID("11111111-1111-4111-8111-111111111111")


def lock_queries(connection: MagicMock) -> list[str]:
    cursor = connection.cursor.return_value.__enter__.return_value
    return [call.args[0].split("(")[0] for call in cursor.execute.call_args_list]


def test_a_child_of_the_run_that_holds_the_lock_does_not_wait_for_it() -> None:
    connection = MagicMock()
    connection.cursor.return_value.__enter__.return_value.fetchall.return_value = [(42,)]

    with instance_lock(connection, TENANT.bytes, "example", "main", parent_session="42", timeout_secs=60):
        pass

    assert lock_queries(connection) == ["SELECT IS_USED_LOCK"]


def test_a_lock_that_another_session_holds_is_taken_as_usual() -> None:
    connection = MagicMock()
    connection.cursor.return_value.__enter__.return_value.fetchall.side_effect = [[(7,)], [(1,)], [(1,)]]

    with instance_lock(connection, TENANT.bytes, "example", "main", parent_session="42", timeout_secs=60):
        pass

    assert lock_queries(connection) == ["SELECT IS_USED_LOCK", "SELECT GET_LOCK", "SELECT RELEASE_LOCK"]


@pytest.mark.parametrize(("acquired", "reply", "code"), [(1, "held 42\n", 0), (0, "busy\n", 3)])
def test_the_lease_holds_the_lock_until_its_input_ends(
    acquired: int, reply: str, code: int, database: MagicMock, monkeypatch: pytest.MonkeyPatch
) -> None:
    database.fetchall.side_effect = [[(acquired,)], [(42,)], [(1,)]]
    stdout = io.StringIO()
    monkeypatch.setattr("sys.stdin", io.StringIO(""))
    monkeypatch.setattr("sys.stdout", stdout)
    env = {
        "INSIGHT_TENANT_ID": str(TENANT),
        **{f"CONNECTOR_SCHEDULES_DB_{key}": "x" for key in ("HOST", "USER", "PASSWORD", "NAME")},
    }

    assert schedule_lock.hold(env, schedule_lock.instance_key(TENANT.bytes, "example", "main")) == code
    assert stdout.getvalue() == reply
    queries = [call.args[0].split("(")[0] for call in database.execute.call_args_list]
    assert queries == (
        ["SELECT GET_LOCK", "SELECT CONNECTION_ID", "SELECT RELEASE_LOCK"] if code == 0 else ["SELECT GET_LOCK"]
    )


@pytest.mark.parametrize(
    ("args", "key"),
    [
        (["--connector", "example", "--source-id", "main"], f"{TENANT}/example/main"),
        (["--object", "definition/example"], "#definition/example"),
    ],
    ids=["instance", "shared-object"],
)
def test_the_lease_locks_an_instance_of_the_tenant_or_an_object_of_every_tenant(
    args: list[str], key: str, database: MagicMock, monkeypatch: pytest.MonkeyPatch
) -> None:
    database.fetchall.side_effect = [[(1,)], [(42,)], [(1,)]]
    monkeypatch.setattr("sys.stdin", io.StringIO(""))
    monkeypatch.setattr("sys.stdout", io.StringIO())
    monkeypatch.setattr("sys.argv", ["schedule_lock.py", "hold", *args])
    monkeypatch.setenv("INSIGHT_TENANT_ID", str(TENANT))
    for name in ("HOST", "USER", "PASSWORD", "NAME"):
        monkeypatch.setenv(f"CONNECTOR_SCHEDULES_DB_{name}", "x")

    assert schedule_lock.main() == 0
    assert database.execute.call_args_list[0].args[1][0] == key


@pytest.mark.parametrize(("value", "secs"), [(None, 60), ("1", 1), ("60", 60)])
def test_the_lock_wait_is_60_seconds_unless_set_shorter(value: str | None, secs: int) -> None:
    env = {} if value is None else {schedule_lock.LOCK_TIMEOUT_ENV: value}
    assert schedule_lock.lock_timeout_secs(env) == secs


@pytest.mark.parametrize("value", ["0", "61", "-1", "", "2s"])
def test_a_lock_wait_outside_1_to_60_seconds_is_refused(value: str) -> None:
    with pytest.raises(ValueError):
        schedule_lock.lock_timeout_secs({schedule_lock.LOCK_TIMEOUT_ENV: value})


def test_a_bad_lock_wait_fails_the_lease_and_prints_no_traceback(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.setattr("sys.argv", ["schedule_lock.py", "hold", "--object", "example"])
    monkeypatch.setenv(schedule_lock.LOCK_TIMEOUT_ENV, "120")

    assert schedule_lock.main() == 1
    assert capsys.readouterr().err == "The instance lock lease failed: ValueError\n"


def test_the_lock_wait_alone_does_not_configure_the_schedule_database() -> None:
    env = {schedule_lock.LOCK_TIMEOUT_ENV: "2"}

    assert read_connector_schedules.read_schedules(env) == {"status": "disabled"}
    assert sweep_connector_schedules.run(env, "") == 0
