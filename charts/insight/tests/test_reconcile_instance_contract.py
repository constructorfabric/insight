from __future__ import annotations

import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]
INSTANCE = ("WorkflowTemplate", "reconcile-instance")
TICK = ("CronWorkflow", "contract-reconcile-loop")
POD_FIELDS = ("podMetadata", "securityContext", "serviceAccountName", "imagePullSecrets", "podGC", "entrypoint")
CONTAINER_FIELDS = ("image", "command", "env", "resources")


def render(*args: str) -> dict[tuple[str, str], dict]:
    result = subprocess.run(
        ["helm", "template", "contract", str(CHART), "-f", str(CHART / "tests/values.yaml"), *args],
        check=True,
        capture_output=True,
        text=True,
    )
    return {(doc["kind"], doc["metadata"]["name"]): doc for doc in yaml.safe_load_all(result.stdout) if doc}


@pytest.fixture(scope="module")
def chart() -> dict[tuple[str, str], dict]:
    subprocess.run(["helm", "dependency", "build", str(CHART), "--skip-refresh"], check=True, capture_output=True)
    return render("--set", "global.imagePullSecrets[0].name=example-pull,gitCliProxy.deploy=true")


def test_instance_run_and_tick_run_the_same_pod(chart: dict[tuple[str, str], dict]) -> None:
    instance = chart[INSTANCE]["spec"]
    tick = chart[TICK]["spec"]["workflowSpec"]
    (instance_run,) = instance["templates"]
    (tick_run,) = tick["templates"]

    for field in POD_FIELDS:
        assert instance.get(field) == tick.get(field), f"should share the pod field {field!r}"
    for field in CONTAINER_FIELDS:
        assert instance_run["container"][field] == tick_run["container"][field], f"should share {field!r}"
    assert instance["serviceAccountName"] == "contract-reconcile"
    assert "GIT_PROXY_TOKEN" in {entry["name"] for entry in instance_run["container"]["env"]}


def test_instance_run_passes_each_parameter_as_one_argument_without_a_shell(
    chart: dict[tuple[str, str], dict],
) -> None:
    instance = chart[INSTANCE]["spec"]
    (container,) = (template["container"] for template in instance["templates"])

    assert instance["arguments"] == {"parameters": [{"name": "tenant"}, {"name": "connector"}, {"name": "source_id"}]}
    assert container["command"] == ["bash", "/ingestion/reconcile-connectors/main.sh"]
    assert container["args"] == [
        "--tenant",
        "{{workflow.parameters.tenant}}",
        "--connector",
        "{{workflow.parameters.connector}}",
        "--source-id",
        "{{workflow.parameters.source_id}}",
    ]


def test_tick_runs_every_instance(chart: dict[tuple[str, str], dict]) -> None:
    (tick_run,) = chart[TICK]["spec"]["workflowSpec"]["templates"]

    assert "args" not in tick_run["container"]


def test_instance_run_stops_after_ten_minutes_and_the_tick_after_thirty(chart: dict[tuple[str, str], dict]) -> None:
    assert chart[INSTANCE]["spec"]["activeDeadlineSeconds"] == 600
    assert chart[TICK]["spec"]["workflowSpec"]["activeDeadlineSeconds"] == 1800


def test_instance_run_follows_the_ingestion_templates_switch() -> None:
    assert INSTANCE not in render("--set", "ingestion.templates.enabled=false")
