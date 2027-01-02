from __future__ import annotations

import concurrent.futures
import io
import json
import os
import secrets
import shlex
import sys
import time
from pathlib import Path
from unittest.mock import MagicMock

import apply_connector_schedule as applier
import pymysql
import pytest
import yaml
from schedule_database import connect
from test_connector_schedule_client import ENV, TENANT
from test_cronworkflow_error_logging import run_caller
from test_render_cronworkflow import _render
from test_schedule_account import LOCK_WAIT_ENV, LOCK_WAIT_SECS, NEIGHBOUR, create_schedule_schema


@pytest.fixture(autouse=True)
def existing_cronworkflow(monkeypatch: pytest.MonkeyPatch) -> None:
    job = {"metadata": {"annotations": {applier.suspension.MANAGED: "true"}}, "spec": {}}
    monkeypatch.setattr(applier.suspension, "cronworkflow", MagicMock(return_value=job))
    monkeypatch.setattr(applier.suspension, "patch", MagicMock())
    monkeypatch.setattr(
        applier.suspension, "read", MagicMock(return_value=applier.suspension.Suspension(False, False, False, "0"))
    )


@pytest.mark.parametrize("crons", [["0 8 * * *"], [], None])
def test_fresh_instance_read_and_apply_share_the_named_lock(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch, crons: list[str] | None
) -> None:
    database.fetchall.side_effect = [
        [(1,)],
        [(1,)],
        [] if crons is None else [("example", "main", 8, json.dumps(crons), None)],
        [(1,)],
        [(1,)],
    ]
    events = []
    database.execute.side_effect = lambda sql, args: events.append(sql.split()[1])
    applied = []

    def apply(manifest: str) -> None:
        assert events == ["GET_LOCK(SHA2(CONCAT(DATABASE(),"] * 2 + ["connector,"], events
        applied.append(yaml.safe_load(manifest))

    monkeypatch.setattr(
        applier.suspension, "patch", lambda _job, _pause, _choice, manifest: apply(yaml.safe_dump(manifest))
    )
    manifest = _render("0 2 * * *").stdout
    applier.run(ENV, "example", "main", manifest)
    assert applied[0]["spec"]["schedules"] == (crons or ["0 2 * * *"])
    assert applied[0]["metadata"]["annotations"]["insight.cyberfabric.com/schedule-origin"] == (
        "api" if crons else "default"
    )
    options = pymysql.connect.call_args.kwargs
    assert options["read_timeout"] == 65
    assert options["init_command"] == "SET SESSION max_statement_time=61"
    database.fetchone.assert_not_called()
    calls = database.execute.call_args_list
    assert calls[0].args == (
        "SELECT GET_LOCK(SHA2(CONCAT(DATABASE(), '/', %s), 256), %s)",
        (f"{TENANT}/example/main", 60),
    )
    assert calls[2].args[1] == (TENANT.bytes, "example", "main")
    assert "WHERE insight_tenant_id = %s AND connector = %s AND source_id = %s" in calls[2].args[0]
    assert calls[-1].args == (
        "SELECT RELEASE_LOCK(SHA2(CONCAT(DATABASE(), '/', %s), 256))",
        (f"{TENANT}/example/main",),
    )


def test_an_apply_under_the_lease_of_its_run_waits_only_for_the_cutover(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch
) -> None:
    database.fetchall.side_effect = [[(42,)], [(1,)], [], [(1,)]]
    applied = MagicMock()
    monkeypatch.setattr(applier.suspension, "patch", lambda _job, _pause, _choice, manifest: applied(manifest))

    applier.run({**ENV, "RECONCILE_INSTANCE_LOCK_SESSION": "42"}, "example", "main", _render("0 2 * * *").stdout)

    applied.assert_called_once()
    locks = [call.args for call in database.execute.call_args_list if "_LOCK(" in call.args[0]]
    assert [args[0].split("(")[0] for args in locks] == [
        "SELECT IS_USED_LOCK",
        "SELECT GET_LOCK",
        "SELECT RELEASE_LOCK",
    ]
    assert locks[1][1][0] == "#tenant-cutover"


@pytest.mark.parametrize("env", [ENV, {**ENV, "RECONCILE_INSTANCE_LOCK_SESSION": "42"}], ids=["own-lock", "lease"])
def test_every_apply_takes_the_instance_lock_before_the_cutover_lock(database: MagicMock, env: dict[str, str]) -> None:
    executed: list[str] = []
    database.execute.side_effect = lambda sql, args: executed.append(f"{sql.split('(')[0]} {args[0]}")

    def answer() -> list[tuple[object, ...]]:
        if executed[-1].startswith("SELECT IS_USED_LOCK"):
            return [(42,)]
        return [(1,)] if "_LOCK" in executed[-1] else []

    database.fetchall.side_effect = answer

    applier.run(env, "example", "main", _render("0 2 * * *").stdout)

    taken = [line.split()[-1] for line in executed if "GET_LOCK" in line or "IS_USED_LOCK" in line]
    assert taken == [f"{TENANT}/example/main", "#tenant-cutover"]


def test_lock_timeout_never_reads_or_applies(database: MagicMock, monkeypatch: pytest.MonkeyPatch) -> None:
    database.fetchall.return_value = [(0,)]
    apply = MagicMock()
    monkeypatch.setattr(
        applier.suspension, "patch", lambda _job, _pause, _choice, manifest: apply(yaml.safe_dump(manifest))
    )
    with pytest.raises(applier.ScheduleReadError, match="lock is busy"):
        applier.run(ENV, "example", "main", "unused")
    database.execute.assert_called_once()
    database.fetchall.assert_called_once()
    apply.assert_not_called()


@pytest.mark.parametrize("failure", ["read", "apply"])
def test_failures_release_the_lock_without_changing_a_schedule(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch, failure: str
) -> None:
    database.fetchall.side_effect = [[(1,)], [(1,)], [("example", "main", 8, '["0 8 * * *"]', None)], [(1,)], [(1,)]]
    if failure == "read":
        database.fetchall.side_effect = [[(1,)], [(1,)], RuntimeError("synthetic read failure"), [(1,)], [(1,)]]
    apply = MagicMock(side_effect=RuntimeError("synthetic apply failure"))
    monkeypatch.setattr(
        applier.suspension, "patch", lambda _job, _pause, _choice, manifest: apply(yaml.safe_dump(manifest))
    )
    with pytest.raises(RuntimeError, match="synthetic"):
        applier.run(ENV, "example", "main", _render("0 2 * * *").stdout)
    assert database.execute.call_args.args[0].startswith("SELECT RELEASE_LOCK")
    assert apply.call_count == (1 if failure == "apply" else 0)


def test_unreachable_database_never_applies(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(pymysql, "connect", MagicMock(side_effect=RuntimeError("synthetic outage")))
    apply = MagicMock()
    monkeypatch.setattr(
        applier.suspension, "patch", lambda _job, _pause, _choice, manifest: apply(yaml.safe_dump(manifest))
    )
    with pytest.raises(RuntimeError):
        applier.run(ENV, "example", "main", "unused")
    apply.assert_not_called()


def test_release_failure_keeps_the_successful_apply_answer(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    database.fetchall.side_effect = [[(1,)], [(1,)], [], [(0,)], [(1,)]]
    apply = MagicMock()
    monkeypatch.setattr(
        applier.suspension, "patch", lambda _job, _pause, _choice, manifest: apply(yaml.safe_dump(manifest))
    )
    monkeypatch.setattr(sys, "stdin", io.StringIO(_render("0 2 * * *").stdout))
    monkeypatch.setattr(sys, "argv", ["apply_connector_schedule.py", "--connector", "example", "--source-id", "main"])
    for key, value in ENV.items():
        monkeypatch.setenv(key, value)
    assert applier.main() == 0
    apply.assert_called_once()
    assert "schedule lock release failed" in capsys.readouterr().err


@pytest.mark.skipif(os.environ.get("SCHEDULE_GRANTS_LIVE") != "1", reason="requires disposable MariaDB")
@pytest.mark.parametrize("mode", ["locked", "changed", "clear", "unreachable"])
def test_pass_waits_then_fails_or_applies_the_fresh_row(tmp_path: Path, mode: str) -> None:
    database_name = "schedule_test_" + secrets.token_hex(6)
    env = {**os.environ, **LOCK_WAIT_ENV, "CONNECTOR_SCHEDULES_DB_NAME": database_name}
    output = tmp_path / "applied.yaml"
    binaries = tmp_path / "bin"
    binaries.mkdir()
    kubectl = binaries / "kubectl"
    kubectl.write_text(
        "#!/bin/sh\n"
        f'case "$*" in *" get cronworkflows.argoproj.io -l "*) echo \'{{"items": []}}\' ;; -n*) ;; '
        f"*) cat > {shlex.quote(str(output))} ;; esac\n"
    )
    kubectl.chmod(0o755)
    with connect({**env, "CONNECTOR_SCHEDULES_DB_NAME": "mysql"}) as connection, connection.cursor() as cursor:
        cursor.execute(  # nosemgrep: python.lang.security.audit.formatted-sql-query.formatted-sql-query, python.sqlalchemy.security.sqlalchemy-execute-raw-query.sqlalchemy-execute-raw-query -- names are generated by the test
            f"CREATE DATABASE `{database_name}`"
        )
        try:
            cursor.execute(  # nosemgrep: python.lang.security.audit.formatted-sql-query.formatted-sql-query, python.sqlalchemy.security.sqlalchemy-execute-raw-query.sqlalchemy-execute-raw-query -- names are generated by the test
                f"USE `{database_name}`"
            )
            create_schedule_schema(cursor)
            for tenant, crons in [(TENANT, '["0 3 * * *"]'), (NEIGHBOUR, '["0 9 * * *"]')]:
                cursor.execute(
                    "INSERT INTO connector_schedules (insight_tenant_id, connector, source_id, crons, revision, updated_by, updated_at) VALUES (%s, 'example-connector', 'main', %s, 1, UNHEX(REPEAT('00',16)), UTC_TIMESTAMP(3))",
                    (tenant.bytes, crons),
                )
            lock_key = f"{TENANT}/example-connector/main"
            cursor.execute("SELECT GET_LOCK(SHA2(CONCAT(DATABASE(), '/', %s),256),0)", (lock_key,))
            assert cursor.fetchone() == (1,)
            assignments = "\n".join(
                f"export {name}={shlex.quote(value)}"
                for name, value in env.items()
                if name.startswith("CONNECTOR_SCHEDULES_DB_") or name in LOCK_WAIT_ENV
            )
            overrides = f"""
            {assignments}
            export INSIGHT_TENANT_ID={TENANT}
            export PATH={shlex.quote(str(binaries))}:"$PATH"
            argo_render_cronworkflow() {{ cat {shlex.quote(str(tmp_path / "base.yaml"))}; }}
            _argo_superseded_names() {{ :; }}
            connector_schedules_read
            """
            (tmp_path / "base.yaml").write_text(_render("0 2 * * *").stdout)
            if mode == "locked":
                started = time.monotonic()
                result = run_caller("reconcile", tmp_path, overrides)
                assert time.monotonic() - started >= LOCK_WAIT_SECS
                assert result.returncode == 1, result.stdout + result.stderr
                assert "schedule instance lock is busy" in result.stdout
                assert not output.exists()
            else:
                cursor.execute("SELECT RELEASE_LOCK(SHA2(CONCAT(DATABASE(), '/', %s),256))", (lock_key,))
                barrier = tmp_path / "snapshot-read"
                resume = tmp_path / "resume"
                overrides += f"""
                reconcile_connections() {{
                  touch {shlex.quote(str(barrier))}
                  while [[ ! -f {shlex.quote(str(resume))} ]]; do sleep 0.05; done
                  printf 'noop\\texample-connection\\tcatalog:example\\n'
                }}
                """
                if mode == "unreachable":
                    overrides += "export CONNECTOR_SCHEDULES_DB_HOST=127.0.0.1 CONNECTOR_SCHEDULES_DB_PORT=1\n"
                    overrides += "unset CONNECTOR_SCHEDULES_DB_HOST_FILE\n"
                with concurrent.futures.ThreadPoolExecutor() as executor:
                    pending = executor.submit(run_caller, "reconcile", tmp_path, overrides)
                    deadline = time.monotonic() + 10
                    while not barrier.exists() and time.monotonic() < deadline:
                        time.sleep(0.05)
                    assert barrier.exists(), "pass did not reach the snapshot barrier"
                    cursor.execute(
                        "UPDATE connector_schedules SET crons=%s, resources=%s, revision=2 WHERE insight_tenant_id=%s",
                        (
                            "[]" if mode == "clear" else '["0 8 * * *"]',
                            '{"dbt_query_memory_bytes":5368709120}',
                            TENANT.bytes,
                        ),
                    )
                    resume.touch()
                    result = pending.result(timeout=15)
                assert result.returncode == (1 if mode == "unreachable" else 0), result.stdout + result.stderr
                if mode == "unreachable":
                    assert not output.exists()
                else:
                    spec = yaml.safe_load(output.read_text())["spec"]
                    assert spec["schedules"] == (["0 2 * * *"] if mode == "clear" else ["0 8 * * *"])
                    params = {p["name"]: p["value"] for p in spec["workflowSpec"]["arguments"]["parameters"]}
                    assert json.loads(params["sync_resources"]) == {"dbt_query_memory_bytes": 5368709120}
        finally:
            cursor.execute(  # nosemgrep: python.lang.security.audit.formatted-sql-query.formatted-sql-query, python.sqlalchemy.security.sqlalchemy-execute-raw-query.sqlalchemy-execute-raw-query -- names are generated by the test
                f"DROP DATABASE `{database_name}`"
            )


@pytest.mark.parametrize("mode", ["changed", "clear", "locked", "unreachable"])
def test_instance_apply_uses_the_lock_client_and_never_the_pass_snapshot(tmp_path: Path, mode: str) -> None:
    modules = tmp_path / "modules"
    modules.mkdir()
    journal = tmp_path / "queries"
    crons = [] if mode == "clear" else ["0 8 * * *"]
    (modules / "pymysql.py").write_text(
        "from pathlib import Path\nfrom unittest.mock import MagicMock\n"
        "cursors = MagicMock()\n"
        "def connect(**options):\n"
        + ("    raise RuntimeError('synthetic outage')\n" if mode == "unreachable" else "")
        + "    connection = MagicMock()\n"
        "    connection.__enter__.return_value = connection\n"
        "    cursor = connection.cursor.return_value.__enter__.return_value\n"
        f"    cursor.fetchall.side_effect = [[{(0,) if mode == 'locked' else (1,)!r}], [(1,)], [('example-connector', 'main', 8, {json.dumps(crons)!r}, None)], [(1,)], [(1,)]]\n"
        "    cursor.fetchone.return_value = (0, 0, 0, '0', 0)\n"
        "    def record(sql, parameters):\n"
        f"        with Path({str(journal)!r}).open('a') as out: out.write(sql + '\\n')\n"
        "    cursor.execute.side_effect = record\n"
        "    return connection\n"
    )
    applied = tmp_path / "applied.yaml"
    binaries = tmp_path / "bin"
    binaries.mkdir()
    kubectl = binaries / "kubectl"
    kubectl.write_text(
        "#!/bin/sh\n"
        f'case "$*" in *" get cronworkflows.argoproj.io -l "*) echo \'{{"items": []}}\' ;; -n*) ;; '
        f"*) cat > {shlex.quote(str(applied))} ;; esac\n"
    )
    kubectl.chmod(0o755)
    deployment = tmp_path / "deployment.yaml"
    deployment.write_text(_render("0 2 * * *").stdout)
    prepared = tmp_path / "prepared"
    overrides = f"""
    export CONNECTOR_SCHEDULES_DB_HOST=example-db CONNECTOR_SCHEDULES_DB_NAME=connectors
    export CONNECTOR_SCHEDULES_DB_USER=example_reader CONNECTOR_SCHEDULES_DB_PASSWORD=synthetic-password
    export INSIGHT_TENANT_ID={TENANT}
    export PYTHONPATH={shlex.quote(str(modules))}:"${{PYTHONPATH-}}"
    export PATH={shlex.quote(str(binaries))}:"$PATH"
    argo_cutover_generation() {{ :; }}
    reconcile_resolve_schedule() {{ printf 'api\\n0 3 * * *'; }}
    reconcile_resolve_deployment_schedule() {{ printf 'default\\n0 2 * * *'; }}
    argo_render_cronworkflow() {{
      printf '%s|%s' "$3" "$7" > {shlex.quote(str(prepared))}
      cat {shlex.quote(str(deployment))}
    }}
    _argo_superseded_names() {{ :; }}
    """
    result = run_caller("reconcile", tmp_path, overrides)
    assert prepared.read_text() == "0 2 * * *|default"
    if mode in {"locked", "unreachable"}:
        assert result.returncode == 1, result.stdout + result.stderr
        assert not applied.exists()
        assert "failed to create/update Argo CronWorkflow" in result.stdout
    else:
        assert result.returncode == 0, result.stdout + result.stderr
        assert yaml.safe_load(applied.read_text())["spec"]["schedules"] == (crons or ["0 2 * * *"])
        queries = journal.read_text().splitlines()
        assert queries[0].startswith("SELECT GET_LOCK")
        assert queries[1].startswith("SELECT GET_LOCK")
        assert "WHERE insight_tenant_id = %s AND connector = %s AND source_id = %s" in queries[2]
        assert queries[-1].startswith("SELECT RELEASE_LOCK")


@pytest.mark.parametrize("submit", [False, True], ids=["cron", "one-shot"])
def test_reconcile_snapshots_the_settings_read_under_the_instance_lock(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch, submit: bool
) -> None:
    manifest = _render("0 2 * * *").stdout
    if submit:
        workflow = yaml.safe_load(manifest)["spec"]["workflowSpec"]
        manifest = yaml.safe_dump({"spec": workflow})
    saved = {"dbt_query_memory_bytes": 5 * 2**30, "identity_cpu_millis": 1250}
    defaults = {"dbt_query_memory_bytes": 3 * 2**30, "dbt_cpu_millis": 500}
    database.fetchall.side_effect = [
        [(1,)],
        [(1,)],
        [("example", "main", 8, '["0 8 * * *"]', json.dumps(saved))],
        [(1,)],
        [(1,)],
    ]
    applied = MagicMock()

    def locked(manifest: str) -> None:
        assert not database.execute.call_args.args[0].startswith("SELECT RELEASE_LOCK")
        applied(manifest)

    if submit:
        monkeypatch.setattr(applier, "create", locked)
    else:
        monkeypatch.setattr(
            applier.suspension, "patch", lambda _job, _pause, _choice, manifest: locked(yaml.safe_dump(manifest))
        )
    applier.run(ENV | {"CONNECTOR_RESOURCE_DEFAULTS": json.dumps(defaults)}, "example", "main", manifest, submit=submit)

    result = yaml.safe_load(applied.call_args.args[0])
    spec = result["spec"] if submit else result["spec"]["workflowSpec"]
    params = {p["name"]: p["value"] for p in spec["arguments"]["parameters"]}
    assert json.loads(params["sync_resources"]) == defaults | saved
    if not submit:
        assert result["spec"]["schedules"] == ["0 8 * * *"]
        assert json.loads(result["metadata"]["annotations"]["insight.cyberfabric.com/deployment-resources"]) == defaults


@pytest.mark.parametrize("prior", ["managed", "legacy", "absent"], ids=["managed", "legacy", "never-set"])
def test_reconcile_removes_a_cleared_source_allocation_only_when_managed(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch, prior: str
) -> None:
    from instance_resources import AIRBYTE_MANAGED

    manifest = _render("0 2 * * *").stdout
    connection = "11111111-1111-1111-1111-111111111111"
    job = yaml.safe_load(manifest) | {"metadata": {"annotations": {applier.suspension.MANAGED: "true"}}}
    if prior == "managed":
        job["metadata"]["annotations"][AIRBYTE_MANAGED] = "true"
    elif prior == "legacy":
        job["spec"]["workflowSpec"]["arguments"]["parameters"].append(
            {"name": "sync_resources", "value": '{"airbyte_cpu_millis":1000}'}
        )
    database.fetchall.side_effect = [[(1,)], [(1,)], [], [(1,)], [(1,)]]
    apply = MagicMock()
    clear = MagicMock()
    monkeypatch.setattr(applier.suspension, "cronworkflow", MagicMock(return_value=job))
    monkeypatch.setattr(
        applier.suspension, "patch", lambda _job, _pause, _choice, manifest: apply(yaml.safe_dump(manifest))
    )
    monkeypatch.setattr(applier, "clear_airbyte_sizes", clear)
    applier.run(ENV, "example", "main", manifest, connection_id=connection)

    if prior != "absent":
        clear.assert_called_once_with(connection)
        assert yaml.safe_load(apply.call_args.args[0])["metadata"]["annotations"][AIRBYTE_MANAGED] == "true"
    else:
        clear.assert_not_called()
        assert AIRBYTE_MANAGED not in yaml.safe_load(apply.call_args.args[0])["metadata"]["annotations"]


def _earlier_cronworkflow(source_id: str, annotations: dict[str, str], *, suspended: bool = False) -> dict:
    job = yaml.safe_load(_render("0 2 * * *").stdout)
    job["metadata"].update(name=f"example-connector-{source_id}-example-sync", annotations=annotations)
    job["spec"]["suspend"] = suspended
    for parameter in job["spec"]["workflowSpec"]["arguments"]["parameters"]:
        if parameter["name"] == "insight_source_id":
            parameter["value"] = source_id
    return job


def _cluster_with(monkeypatch: pytest.MonkeyPatch, *earlier: dict) -> MagicMock:
    monkeypatch.setattr(applier.suspension, "cronworkflow", MagicMock(return_value=None))

    def kubectl(argv: list[str], **_: object) -> MagicMock:
        assert argv[:5] == ["kubectl", "-n", "insight", "get", "cronworkflows.argoproj.io"], argv
        selector = dict(term.split("=", 1) for term in argv[argv.index("-l") + 1].split(","))
        items = [job for job in earlier if selector.items() <= job["metadata"]["labels"].items()]
        return MagicMock(stdout=json.dumps({"items": items}))

    monkeypatch.setattr(applier.subprocess, "run", kubectl)
    create = MagicMock()
    monkeypatch.setattr(applier, "create", create)
    return create


@pytest.mark.parametrize(("source_id", "carried"), [("main", True), ("second", False)], ids=["own", "of-a-sibling"])
def test_the_rename_keeps_the_airbyte_size_ownership_that_the_service_recorded(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch, source_id: str, carried: bool
) -> None:
    from instance_resources import AIRBYTE_MANAGED

    connection = "11111111-1111-1111-1111-111111111111"
    database.fetchall.side_effect = [
        [(1,)],
        [(1,)],
        [("example-connector", "main", 3, "[]", '{"dbt_cpu_millis": 500}')],
        [(1,)],
        [(1,)],
    ]
    manifest = _render("0 2 * * *").stdout
    create = _cluster_with(monkeypatch, _earlier_cronworkflow(source_id, {AIRBYTE_MANAGED: "true"}))
    clear = MagicMock()
    monkeypatch.setattr(applier, "clear_airbyte_sizes", clear)

    applier.run(ENV, "example-connector", "main", manifest, connection_id=connection)

    created = yaml.safe_load(create.call_args.args[0])
    parameters = {p["name"]: p["value"] for p in created["spec"]["workflowSpec"]["arguments"]["parameters"]}
    assert json.loads(parameters["sync_resources"]) == {"dbt_cpu_millis": 500}
    assert (created["metadata"]["annotations"].get(AIRBYTE_MANAGED) == "true") is carried
    assert clear.call_args_list == ([((connection,),)] if carried else [])


def test_the_rename_keeps_an_operator_pause(database: MagicMock, monkeypatch: pytest.MonkeyPatch) -> None:
    database.fetchall.side_effect = [[(1,)], [(1,)], [], [(1,)], [(1,)]]
    statements: list[str] = []
    database.execute.side_effect = lambda sql, args: statements.append(sql)
    manifest = _render("0 2 * * *").stdout
    create = _cluster_with(monkeypatch, _earlier_cronworkflow("main", {}, suspended=True))
    create.side_effect = lambda _: statements.append("CREATE")

    applier.run(ENV, "example-connector", "main", manifest)

    paused = [index for index, sql in enumerate(statements) if "legacy_paused = TRUE" in sql]
    assert paused, "the pause of the earlier CronWorkflow was not recorded"
    assert paused[0] < statements.index("CREATE")


@pytest.mark.parametrize(
    ("annotations", "source_id", "carried"),
    [({}, "main", True), ({applier.suspension.RETIRED: "true"}, "main", False), ({}, "second", False)],
    ids=["operator-pause", "retired", "of-a-sibling"],
)
def test_without_the_schedules_database_the_rename_keeps_an_operator_pause(
    monkeypatch: pytest.MonkeyPatch, annotations: dict[str, str], source_id: str, carried: bool
) -> None:
    manifest = _render("0 2 * * *").stdout
    create = _cluster_with(monkeypatch, _earlier_cronworkflow(source_id, annotations, suspended=True))
    apply = MagicMock()
    monkeypatch.setattr(applier, "apply", apply)

    applier.run({}, "example-connector", "main", manifest)

    if carried:
        assert apply.call_count == 0, "a pause in an apply is removed by the next apply"
        assert yaml.safe_load(create.call_args.args[0])["spec"]["suspend"] is True
    else:
        assert create.call_count == 0
        assert "suspend" not in yaml.safe_load(apply.call_args.args[0])["spec"]


def test_the_suspend_of_a_retired_cronworkflow_is_not_an_operator_pause(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch
) -> None:
    database.fetchall.side_effect = [[(1,)], [(1,)], [], [(1,)], [(1,)]]
    statements: list[str] = []
    database.execute.side_effect = lambda sql, args: statements.append(sql)
    manifest = _render("0 2 * * *").stdout
    _cluster_with(monkeypatch, _earlier_cronworkflow("main", {applier.suspension.RETIRED: "true"}, suspended=True))

    applier.run(ENV, "example-connector", "main", manifest)

    assert not [sql for sql in statements if "legacy_paused = TRUE" in sql]
