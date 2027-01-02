from __future__ import annotations

import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]
REBUILD = ("WorkflowTemplate", "connector-removal-rebuild")


@pytest.fixture(scope="module")
def chart() -> dict[tuple[str, str], dict]:
    subprocess.run(["helm", "dependency", "build", str(CHART), "--skip-refresh"], check=True, capture_output=True)
    result = subprocess.run(
        ["helm", "template", "contract", str(CHART), "-f", str(CHART / "tests/values.yaml")],
        check=True,
        capture_output=True,
        text=True,
    )
    return {(doc["kind"], doc["metadata"]["name"]): doc for doc in yaml.safe_load_all(result.stdout) if doc}


def test_the_rebuild_only_runs_full_refreshes_of_dbt_under_the_locks_of_a_sync(
    chart: dict[tuple[str, str], dict],
) -> None:
    (template,) = chart[REBUILD]["spec"]["templates"]
    tasks = {task["name"]: task for task in template["dag"]["tasks"]}
    parameters = {
        name: {entry["name"]: entry["value"] for entry in task["arguments"]["parameters"]}
        for name, task in tasks.items()
    }

    assert {task["templateRef"]["template"] for task in tasks.values()} == {"run"}
    assert {task["templateRef"]["name"] for task in tasks.values()} == {"dbt-run"}
    assert {each["dbt_full_refresh"] for each in parameters.values()} == {"true"}
    assert parameters["identity-inputs"]["lock_group"] == "staging"
    assert parameters["identity-inputs"]["dbt_select"] == "identity_inputs"
    assert parameters["downstream"]["lock_group"] == "downstream"
    for name in ("dbt_select", "dbt_exclude"):
        assert parameters["downstream"][name] == f"{{{{workflow.parameters.{name}}}}}"
    assert tasks["downstream"]["depends"] == "identity-inputs.Succeeded"


def test_every_input_of_the_dbt_step_without_a_default_gets_a_value(chart: dict[tuple[str, str], dict]) -> None:
    (step,) = chart["WorkflowTemplate", "dbt-run"]["spec"]["templates"]
    required = {entry["name"] for entry in step["inputs"]["parameters"] if "default" not in entry}
    (template,) = chart[REBUILD]["spec"]["templates"]

    for task in template["dag"]["tasks"]:
        assert required <= {entry["name"] for entry in task["arguments"]["parameters"]}, task["name"]


def test_a_finished_rebuild_outlives_the_ticks_that_read_it_and_a_stuck_one_ends(
    chart: dict[tuple[str, str], dict],
) -> None:
    spec = chart[REBUILD]["spec"]
    (step,) = chart["WorkflowTemplate", "dbt-run"]["spec"]["templates"]

    assert spec["ttlStrategy"] == {"secondsAfterCompletion": 604800}
    assert spec["activeDeadlineSeconds"] > 2 * step["activeDeadlineSeconds"]


def test_reconcile_may_list_and_create_the_rebuild(chart: dict[tuple[str, str], dict]) -> None:
    rules = chart["Role", "contract-reconcile"]["rules"]
    (workflows,) = (rule for rule in rules if "workflows" in rule["resources"])

    assert {"list", "create"} <= set(workflows["verbs"])
