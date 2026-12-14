from __future__ import annotations

import os
import subprocess
from unittest.mock import MagicMock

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
        database.fetchone.return_value = (1, 0, int(technical), "saved-choice")
        database.fetchall.side_effect = (
            [[(1,)], [(1,)], [(1,)], [(1,)]] if technical else [[(1,)], [(1,)], [], [(1,)], [(1,)]]
        )
        assert applier.run(ENV, "example", "main", workflow, submit=True) is not technical
    create.assert_called_once()


def test_new_cronworkflow_carries_effective_pause_before_creation(
    database: MagicMock, monkeypatch: pytest.MonkeyPatch
) -> None:
    database.fetchall.side_effect = [[(1,)], [(1,)], [], [(1,)], [(1,)]]
    database.fetchone.return_value = (0, 0, 1, "saved-choice")
    create = MagicMock()
    monkeypatch.setattr(applier, "create", create)
    monkeypatch.setattr(suspension, "cronworkflow", MagicMock(return_value=None))
    manifest = _render("0 2 * * *").stdout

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
    database.fetchone.return_value = (1, 0, 0, "saved-choice")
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
