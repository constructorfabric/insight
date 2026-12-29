from __future__ import annotations

import json
import os
import subprocess
import sys
from collections.abc import Iterator
from contextlib import contextmanager
from unittest.mock import MagicMock
from uuid import UUID

import apply_connector_schedule as applier
import connector_suspension as suspension
import pytest
import yaml
from schedule_database import connect
from test_connector_schedule_client import ENV, TENANT
from test_render_cronworkflow import _render
from test_schedule_delete import live_schedules as live_schedules


def test_one_shot_is_gated_by_technical_pause_only(database: MagicMock, monkeypatch: pytest.MonkeyPatch) -> None:
    create = MagicMock()
    monkeypatch.setattr(applier, "create", create)
    manifest = _render("0 2 * * *").stdout
    workflow = yaml.safe_dump({"spec": yaml.safe_load(manifest)["spec"]["workflowSpec"]})

    for technical in (True, False):
        database.fetchone.return_value = (1, 0, int(technical), "saved-choice", 0)
        database.fetchall.side_effect = (
            [[(1,)], [(1,)], [(1,)], [(1,)]] if technical else [[(1,)], [(1,)], [], [(1,)], [(1,)]]
        )
        assert applier.run(ENV, "example", "main", workflow, submit=True) is not technical
    create.assert_called_once()


OTHER_TENANT = UUID("b0000000-0000-4000-8000-000000000002")


def test_suspended_tenant_pauses_only_its_own_schedules(database: MagicMock, monkeypatch: pytest.MonkeyPatch) -> None:
    database.fetchone.return_value = (0, 0, 0, "0", 0)
    monkeypatch.setenv("INSIGHT_SUSPENDED_TENANTS", json.dumps([str(TENANT)]))
    connection = MagicMock()
    connection.cursor.return_value.__enter__.return_value = database

    suspended = suspension.read(connection, TENANT.bytes, "example", "main")
    other = suspension.read(connection, OTHER_TENANT.bytes, "example", "main")

    assert (suspended.tenant, suspended.effective, suspended.blocks_runs) == (True, True, True)
    assert (other.tenant, other.effective, other.blocks_runs) == (False, False, False)


def test_suspended_tenants_reads_the_chart_list() -> None:
    assert suspension.suspended_tenants({}) == frozenset()
    assert suspension.suspended_tenants({"INSIGHT_SUSPENDED_TENANTS": "[]"}) == frozenset()
    assert suspension.suspended_tenants({"INSIGHT_SUSPENDED_TENANTS": json.dumps([str(TENANT)])}) == {TENANT.bytes}
    with pytest.raises(ValueError):
        suspension.suspended_tenants({"INSIGHT_SUSPENDED_TENANTS": '["not-a-uuid"]'})


def test_one_shot_of_a_suspended_tenant_is_refused(database: MagicMock, monkeypatch: pytest.MonkeyPatch) -> None:
    create = MagicMock()
    monkeypatch.setattr(applier, "create", create)
    monkeypatch.setenv("INSIGHT_SUSPENDED_TENANTS", json.dumps([str(TENANT)]))
    manifest = _render("0 2 * * *").stdout
    workflow = yaml.safe_dump({"spec": yaml.safe_load(manifest)["spec"]["workflowSpec"]})
    database.fetchone.return_value = (0, 0, 0, "saved-choice", 0)

    database.fetchall.side_effect = [[(1,)], [(1,)], [(1,)], [(1,)]]
    assert applier.run(ENV, "example", "main", workflow, submit=True) is False
    create.assert_not_called()

    database.fetchall.side_effect = [[(1,)], [(1,)], [], [(1,)], [(1,)]]
    other = ENV | {"INSIGHT_TENANT_ID": str(OTHER_TENANT)}
    assert applier.run(other, "example", "main", workflow, submit=True) is True
    create.assert_called_once()


def test_new_cronworkflow_of_a_suspended_tenant_is_created_paused(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch
) -> None:
    database.fetchone.return_value = (0, 0, 0, "saved-choice", 0)
    create = MagicMock()
    monkeypatch.setattr(applier, "create", create)
    monkeypatch.setattr(suspension, "cronworkflow", MagicMock(return_value=None))
    monkeypatch.setenv("INSIGHT_SUSPENDED_TENANTS", json.dumps([str(TENANT)]))
    manifest = _render("0 2 * * *").stdout
    monkeypatch.setattr(applier.subprocess, "run", MagicMock(return_value=MagicMock(stdout='{"items": []}')))

    for env, paused in ((ENV, True), (ENV | {"INSIGHT_TENANT_ID": str(OTHER_TENANT)}, False)):
        database.fetchall.side_effect = [[(1,)], [(1,)], [], [(1,)], [(1,)]]
        assert applier.run(env, "example", "main", manifest)
        assert yaml.safe_load(create.call_args.args[0])["spec"]["suspend"] is paused


def test_new_cronworkflow_carries_effective_pause_before_creation(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch
) -> None:
    database.fetchall.side_effect = [[(1,)], [(1,)], [], [(1,)], [(1,)]]
    database.fetchone.return_value = (0, 0, 1, "saved-choice", 0)
    create = MagicMock()
    manifest = _render("0 2 * * *").stdout
    monkeypatch.setattr(applier, "create", create)
    monkeypatch.setattr(suspension, "cronworkflow", MagicMock(return_value=None))
    monkeypatch.setattr(applier.subprocess, "run", MagicMock(return_value=MagicMock(stdout='{"items": []}')))

    assert applier.run(ENV, "example", "main", manifest)
    rendered = yaml.safe_load(create.call_args.args[0])
    assert rendered["spec"]["suspend"] is True
    assert rendered["metadata"]["annotations"][suspension.CHOICE] == "saved-choice"


def test_cutover_and_recreate_against_real_cronworkflow(live_schedules: dict[str, str]) -> None:
    namespace = os.environ.get("SCHEDULE_TEST_KUBE_NAMESPACE")
    if not namespace:
        pytest.skip("requires an isolated SCHEDULE_TEST_KUBE_NAMESPACE with the Argo CRD installed")

    name = "example-main-suspension-test"
    manifest = yaml.safe_load(_render("0 2 * * *").stdout)
    manifest["metadata"].update(name=name, namespace=namespace)
    manifest["metadata"]["labels"]["insight.cyberfabric.com/connector"] = "pause-example"
    manifest["spec"]["schedules"] = ["0 0 29 2 *"]
    manifest["spec"]["workflowSpec"] = {
        "entrypoint": "noop",
        "arguments": {"parameters": [{"name": "insight_source_id", "value": "main"}]},
        "templates": [{"name": "noop", "suspend": {}}],
    }
    rendered = yaml.safe_dump(manifest, sort_keys=False)
    connector = "pause-example"

    def live() -> dict:
        job = suspension.cronworkflow(namespace, name)
        assert job is not None
        return job

    def delete() -> None:
        subprocess.run(
            ["kubectl", "-n", namespace, "delete", "cronworkflow", name, "--ignore-not-found"], check=True, timeout=30
        )

    with connect(live_schedules) as connection, connection.cursor() as cursor:
        try:
            applier.run(live_schedules, connector, "main", rendered)
            assert live()["spec"]["suspend"] is False
            cursor.execute(
                """INSERT INTO connector_suspensions (connector, source_id, manual_paused, manual_revision)
                   VALUES (%s, 'main', TRUE, UUID())""",
                (connector,),
            )
            applier.run(live_schedules, connector, "main", rendered)
            previous = live()
            assert previous["spec"]["suspend"] is True
            delete()
            applier.run(live_schedules, connector, "main", rendered)
            assert live()["metadata"]["uid"] != previous["metadata"]["uid"]
            assert live()["spec"]["suspend"] is True

            suspension.set_phase(connection, "start")
            generation = suspension.catalog_generation(connection)
            assert generation is not None
            cursor.execute(
                "UPDATE connector_suspensions SET manual_paused = FALSE WHERE connector = %s AND source_id = 'main'",
                (connector,),
            )
            applier.run(live_schedules, connector, "main", rendered, catalog_generation=generation)
            assert live()["spec"]["suspend"] is True

            suspension.set_phase(connection, "catalog")
            applier.run(live_schedules, connector, "main", rendered, catalog_generation=generation)
            assert live()["spec"]["suspend"] is False
            assert live()["metadata"]["annotations"][suspension.MANAGED] == "true"
            cursor.execute("SELECT catalog_generation FROM connector_suspensions WHERE connector = %s", (connector,))
            assert cursor.fetchone() == (generation,)
        finally:
            delete()


def test_deleted_update_cannot_recreate_without_a_suspension_flag(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch
) -> None:
    database.fetchall.side_effect = [[(1,)], [(1,)], [], [(1,)], [(1,)]]
    database.fetchone.return_value = (1, 0, 0, "saved-choice", 0)
    job = {"metadata": {"annotations": {suspension.MANAGED: "true"}}, "spec": {"suspend": True}}
    monkeypatch.setattr(suspension, "cronworkflow", MagicMock(return_value=job))
    monkeypatch.setattr(
        suspension, "patch", MagicMock(side_effect=subprocess.CalledProcessError(1, ["kubectl"], stderr="(NotFound)"))
    )
    create = MagicMock()
    monkeypatch.setattr(applier, "create", create)
    manifest = _render("0 2 * * *").stdout

    with pytest.raises(subprocess.CalledProcessError, match="non-zero exit status"):
        applier.run(ENV, "example", "main", manifest)
    create.assert_not_called()


def test_legacy_pause_is_captured_only_without_the_managed_marker(database: MagicMock) -> None:
    connection = database.connection
    connection.cursor.return_value.__enter__.return_value = database
    for paused, managed in ((False, False), (True, True), (True, False)):
        annotations = {suspension.MANAGED: "true"} if managed else {}
        suspension.remember_legacy(
            connection,
            TENANT.bytes,
            "example",
            "main",
            {"metadata": {"annotations": annotations}, "spec": {"suspend": paused}},
        )
    database.execute.assert_called_once()
    query, parameters = database.execute.call_args.args
    assert "ON DUPLICATE KEY UPDATE legacy_paused = TRUE" in query
    assert parameters == (TENANT.bytes, "example", "main")


@pytest.mark.parametrize("manual", [True, False], ids=["manual-pause", "no-pause"])
def test_unapplied_settings_suspend_the_schedule_and_applied_settings_lift_only_that_suspension(
    live_schedules: dict[str, str], monkeypatch: pytest.MonkeyPatch, manual: bool
) -> None:
    job = {"metadata": {"name": "example-main", "namespace": "example", "annotations": {}}, "spec": {"suspend": False}}
    patched: list[bool] = []
    monkeypatch.setattr(suspension, "instance_cronworkflows", MagicMock(return_value=[job]))
    monkeypatch.setattr(suspension, "patch", lambda _job, suspended, _choice, _manifest=None: patched.append(suspended))

    with connect(live_schedules) as connection, connection.cursor() as cursor:
        if manual:
            cursor.execute(
                """INSERT INTO connector_suspensions (insight_tenant_id, connector, source_id, manual_paused)
                   VALUES (%s, 'example', 'main', TRUE)""",
                (TENANT.bytes,),
            )

        for _ in range(2):
            suspension.suspend_unapplied_settings(connection, TENANT.bytes, str(TENANT), "example", "main", "example")
        assert patched == [True, True]
        assert suspension.read(connection, TENANT.bytes, "example", "main").effective

        suspension.lift_unapplied_settings(connection, TENANT.bytes, "example", "main")
        assert patched == [True, True], "the apply after the catalog refresh resumes the schedule, not the lift"
        state = suspension.read(connection, TENANT.bytes, "example", "main")
        assert (state.manual, state.effective) == (manual, manual)


def test_unapplied_settings_suspend_each_cronworkflow_of_the_instance_under_any_name(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch
) -> None:
    def job(name: str, source_id: str) -> dict:
        labels = {
            "app.kubernetes.io/component": "connector-sync",
            "insight.cyberfabric.com/tenant": str(TENANT),
            "insight.cyberfabric.com/connector": "example",
        }
        parameters = [{"name": "insight_source_id", "value": source_id}]
        return {
            "metadata": {"name": name, "namespace": "example", "labels": labels, "annotations": {}},
            "spec": {"suspend": False, "workflowSpec": {"arguments": {"parameters": parameters}}},
        }

    jobs = [job("example-main", "main"), job("example-earlier-name", "main"), job("example-other", "other")]

    def kubectl(args: list[str], **_: object) -> subprocess.CompletedProcess[str]:
        if "-l" in args:
            wanted = dict(pair.split("=") for pair in args[args.index("-l") + 1].split(","))
            listed = [each for each in jobs if wanted.items() <= each["metadata"]["labels"].items()]
            return subprocess.CompletedProcess(args, 0, json.dumps({"items": listed}), "")
        found = next((each for each in jobs if each["metadata"]["name"] == args[5]), None)
        return subprocess.CompletedProcess(args, 0, json.dumps(found) if found else "", "")

    patched: list[str] = []
    monkeypatch.setattr(suspension.subprocess, "run", kubectl)
    monkeypatch.setattr(
        suspension, "patch", lambda job, suspended, _choice, _manifest=None: patched.append(job["metadata"]["name"])
    )
    connection = database.connection
    connection.cursor.return_value.__enter__.return_value = database
    database.fetchall.return_value = [(1,)]
    database.fetchone.return_value = (0, 0, 0, "0", 1)

    suspension.suspend_unapplied_settings(connection, TENANT.bytes, str(TENANT), "example", "main", "example")

    assert sorted(patched) == ["example-earlier-name", "example-main"], "a schedule under an earlier name syncs too"


MAIN = suspension.Part("example", "main", "secrets/example")
BUNDLED = suspension.Part("example-bundled", "main", "secrets/example")
SECOND = suspension.Part("example-second", "main", "secrets/example")
OWN_SECRET = suspension.Part("example-bundled", "main", "secrets/example-bundled")
FAILED = suspension.Marks(settings_unapplied=True)
STOPPED = suspension.Marks(bundle_unapplied=True)
FAILED_AND_STOPPED = suspension.Marks(settings_unapplied=True, bundle_unapplied=True)


@pytest.mark.parametrize(
    ("parts", "marks", "changes"),
    [
        ([MAIN, BUNDLED, SECOND], {}, {}),
        ([MAIN, BUNDLED, SECOND], {BUNDLED: FAILED}, {MAIN: True, SECOND: True}),
        ([MAIN, BUNDLED], {MAIN: FAILED}, {BUNDLED: True}),
        ([MAIN, BUNDLED], {MAIN: STOPPED, BUNDLED: FAILED}, {}),
        ([MAIN, BUNDLED], {MAIN: FAILED, BUNDLED: FAILED}, {MAIN: True, BUNDLED: True}),
        ([MAIN, BUNDLED], {MAIN: STOPPED, BUNDLED: FAILED_AND_STOPPED}, {BUNDLED: False}),
        ([MAIN, BUNDLED, SECOND], {MAIN: STOPPED, SECOND: STOPPED}, {MAIN: False, SECOND: False}),
        ([MAIN, OWN_SECRET], {OWN_SECRET: FAILED}, {}),
        ([MAIN, OWN_SECRET], {MAIN: STOPPED, OWN_SECRET: FAILED}, {MAIN: False}),
    ],
    ids=[
        "all-passed",
        "a-failed-part-stops-every-other-part",
        "a-failed-main-stops-its-parts",
        "a-part-stays-stopped-while-another-fails",
        "two-failed-parts-stop-each-other",
        "two-failed-parts-never-wait-for-each-other",
        "the-last-pass-resumes-every-part",
        "a-part-with-its-own-secret-stops-nothing",
        "a-part-that-moved-to-its-own-secret-resumes-the-main",
    ],
)
def test_a_part_is_stopped_while_another_part_on_its_secret_has_unapplied_settings(
    parts: list[suspension.Part], marks: dict[suspension.Part, suspension.Marks], changes: dict[suspension.Part, bool]
) -> None:
    stored = {(part.connector, part.source_id): mark for part, mark in marks.items()}

    assert suspension.bundle_changes(parts, stored) == changes


def test_no_schedule_changes_when_the_marks_exceed_the_read_limit(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    stored = [("example", "main", 0, 1), ("example-bundled", "main", 1, 0)]

    @contextmanager
    def lock(*_: object, **__: object) -> Iterator[None]:
        yield

    monkeypatch.setattr(suspension, "MAX_ROWS", 1)
    monkeypatch.setattr(suspension, "instance_lock", lock)
    monkeypatch.setattr(suspension, "instance_cronworkflows", MagicMock(return_value=[]))
    database.fetchall.side_effect = lambda: stored[: database.execute.call_args.args[1][1]]
    connection = database.connection
    connection.cursor.return_value.__enter__.return_value = database
    monkeypatch.setattr(sys, "argv", ["settle", "settle-bundles", "--namespace", "example", "--tenant", str(TENANT)])
    monkeypatch.setattr(sys, "stdin", ["\t".join(part) for part in (MAIN, BUNDLED)])
    for key, value in ENV.items():
        monkeypatch.setenv(key, value)

    assert suspension.main() == 1
    assert capsys.readouterr().err == "connector suspension failed: mark snapshot exceeds limit\n"

    assert not any("INSERT" in call.args[0] for call in database.execute.call_args_list)


@pytest.mark.parametrize("manual", [True, False], ids=["manual-pause", "no-pause"])
def test_a_resume_of_a_bundle_holds_one_instance_lock_at_a_time_and_keeps_manual_pauses_and_retired_schedules(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch, manual: bool
) -> None:
    marks = {("example", "main"): STOPPED, ("example-second", "main"): STOPPED}
    events: list[str] = []

    @contextmanager
    def lock(_connection: object, _tenant: bytes, connector: str, _source: str, *, timeout_secs: int) -> Iterator[None]:
        events.append(f"lock {connector}")
        yield
        events.append(f"unlock {connector}")

    def write(_query: str, parameters: tuple[bytes, str, str, bool]) -> None:
        _, connector, source_id, stop = parameters
        marks[connector, source_id] = suspension.Marks(bundle_unapplied=stop)

    def read(_connection: object, _tenant: bytes, connector: str, source_id: str) -> suspension.Suspension:
        stopped = marks[connector, source_id].bundle_unapplied
        return suspension.Suspension(manual, False, False, "0", settings_unapplied=stopped)

    def jobs(_namespace: str, _tenant: str, connector: str, _source: str) -> list[dict]:
        managed = {suspension.MANAGED: "true"}
        return [
            {
                "metadata": {"name": connector, "namespace": "example", "annotations": managed},
                "spec": {"suspend": True},
            },
            {"metadata": {"name": "retired", "annotations": managed | {suspension.RETIRED: "true"}}},
        ]

    monkeypatch.setattr(suspension, "instance_lock", lock)
    monkeypatch.setattr(suspension, "read_marks", lambda *_: marks)
    monkeypatch.setattr(suspension, "read", read)
    monkeypatch.setattr(suspension, "instance_cronworkflows", jobs)
    monkeypatch.setattr(
        suspension,
        "patch",
        lambda job, suspended, _choice, _manifest=None: events.append(f"{job['metadata']['name']} suspend={suspended}"),
    )
    database.execute.side_effect = write
    connection = database.connection
    connection.cursor.return_value.__enter__.return_value = database

    for _ in range(2):
        suspension.settle_bundles(connection, TENANT.bytes, str(TENANT), [MAIN, BUNDLED, SECOND], "example")

    assert events == [
        event
        for connector in ("example", "example-second")
        for event in (f"lock {connector}", f"{connector} suspend={manual}", f"unlock {connector}")
    ], "a second pass changes nothing"


@pytest.mark.parametrize("manual", [True, False], ids=["manual-pause", "no-pause"])
def test_the_main_resumes_only_after_every_part_passed_and_a_manual_pause_stays(
    live_schedules: dict[str, str], monkeypatch: pytest.MonkeyPatch, manual: bool
) -> None:
    patched: list[tuple[str, bool]] = []

    def jobs(_namespace: str, _tenant: str, connector: str, _source_id: str) -> list[dict]:
        metadata = {"name": connector, "namespace": "example", "annotations": {suspension.MANAGED: "true"}}
        return [{"metadata": metadata, "spec": {"suspend": False}}]

    monkeypatch.setattr(suspension, "instance_cronworkflows", jobs)
    monkeypatch.setattr(
        suspension,
        "patch",
        lambda job, suspended, _choice, _manifest=None: patched.append((job["metadata"]["name"], suspended)),
    )

    with connect(live_schedules) as connection, connection.cursor() as cursor:

        def settle() -> list[tuple[str, bool]]:
            patched.clear()
            suspension.settle_bundles(connection, TENANT.bytes, str(TENANT), [MAIN, BUNDLED], "example")
            return list(patched)

        if manual:
            cursor.execute(
                """INSERT INTO connector_suspensions (insight_tenant_id, connector, source_id, manual_paused)
                   VALUES (%s, 'example', 'main', TRUE)""",
                (TENANT.bytes,),
            )
        suspension.suspend_unapplied_settings(
            connection, TENANT.bytes, str(TENANT), "example-bundled", "main", "example"
        )
        assert settle() == [("example", True)]

        suspension.lift_unapplied_settings(connection, TENANT.bytes, "example", "main")
        assert settle() == []
        assert suspension.read(connection, TENANT.bytes, "example", "main").effective

        suspension.lift_unapplied_settings(connection, TENANT.bytes, "example-bundled", "main")
        assert settle() == [("example", manual)]
        state = suspension.read(connection, TENANT.bytes, "example", "main")
        assert (state.manual, state.effective) == (manual, manual)


def test_a_schedule_loses_the_workflow_fields_its_render_no_longer_has(monkeypatch: pytest.MonkeyPatch) -> None:
    live = {
        "metadata": {
            "name": "example-connector-example-sync",
            "namespace": "insight",
            "uid": "1",
            "resourceVersion": "1",
        },
        "spec": {
            "workflowSpec": {
                "serviceAccountName": "example-reconcile",
                "workflowTemplateRef": {"name": "example-template"},
            }
        },
    }
    manifest = yaml.safe_load(_render("0 2 * * *").stdout)
    calls: list[list[str]] = []
    monkeypatch.setattr(
        suspension.subprocess,
        "run",
        lambda args, **_: calls.append(args) or subprocess.CompletedProcess(args, 0, "", ""),
    )

    suspension.patch(live, False, "none", manifest)

    (args,) = calls
    payload = json.loads(args[args.index("-p") + 1])
    assert args[args.index("--type") + 1] == "merge"
    assert payload["spec"]["workflowSpec"] == manifest["spec"]["workflowSpec"] | {"serviceAccountName": None}
