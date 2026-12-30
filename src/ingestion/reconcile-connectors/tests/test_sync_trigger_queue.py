"""Reconcile queues at most one plain triggered sync of an instance.

Every run of a connection waits for the mutex of that connection. A second plain
run with the same parameters that waits behind the first one syncs nothing new.
A run with `dbt --full-refresh` does work that no other run does, so reconcile
always submits it.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest
from test_cronworkflow_error_logging import STUBS

ROOT = Path(__file__).resolve().parents[1]
COMPLETED = "workflows.argoproj.io/completed"
PARAMETERS = {
    "connection_name": "example-connection",
    "insight_source_id": "main",
    "data_source": "example-connector",
    "dbt_select": "tag:example+",
    "dbt_select_staging": "",
    "dbt_full_refresh": "false",
}

#: Applies the label selector as the API server does, warns on stderr, and keeps each created Workflow.
KUBECTL = """
import json, sys, yaml

store, *argv = sys.argv[1:]
workflows = json.load(open(store))

def matches(labels, term):
    key, value = term.split("=", 1)
    return labels.get(key[:-1]) != value if key.endswith("!") else labels.get(key) == value

if "create" in argv:
    created = yaml.safe_load(sys.stdin)
    created["metadata"]["name"] = f"example-new-{len(workflows)}"
    json.dump([*workflows, created], open(store, "w"))
elif "workflows.argoproj.io" in argv:
    terms = argv[argv.index("-l") + 1].split(",")
    print("Warning: example notice", file=sys.stderr)
    print(json.dumps({"items": [w for w in workflows if all(matches(w["metadata"]["labels"], t) for t in terms)]}))
else:
    print('{"metadata": {"resourceVersion": "1"}, "data": {}}')
"""


def workflow(
    status: dict[str, Any] | None,
    *,
    name: str = "example-earlier",
    parameters: dict[str, str] | None = None,
    tenant: str = "example-tenant",
    connector: str = "example-connector",
    completed: str = "false",
) -> dict[str, Any]:
    labels = {
        "app.kubernetes.io/component": "connector-sync-trigger",
        "insight.cyberfabric.com/tenant": tenant,
        "insight.cyberfabric.com/connector": connector,
        COMPLETED: completed,
    }
    return {
        "metadata": {"name": name, "labels": labels},
        "spec": {
            "arguments": {
                "parameters": [
                    {"name": key, "value": value} for key, value in {**PARAMETERS, **(parameters or {})}.items()
                ]
            }
        },
        "status": status or {},
    }


def pipeline(phase: str, *, step: str = "") -> dict[str, Any]:
    """Argo gives a Workflow the phase Running while its `pipeline` node waits for the mutex."""
    nodes = {"example": {"type": "DAG", "templateName": "pipeline", "phase": phase}}
    if step:
        nodes["example-step"] = {"type": "Pod", "templateName": "run", "phase": step}
    return {"phase": "Running", "nodes": nodes}


def passes(
    tmp_path: Path, workflows: list[dict[str, Any]], *, bump: str = "none", count: int = 1, overrides: str = ""
) -> str:
    """The log of <count> passes that each owe the instance a sync."""
    store = tmp_path / "workflows.json"
    store.write_text(json.dumps(workflows), encoding="utf-8")
    (tmp_path / "kubectl.py").write_text(KUBECTL, encoding="utf-8")
    (tmp_path / "descriptor.yaml").write_text("name: example-connector\n", encoding="utf-8")
    script = f"""
    set -uo pipefail
    export INSIGHT_NAMESPACE=example-namespace CONNECTORS_DIR="{tmp_path}"
    export AIRBYTE_URL=http://127.0.0.1:1 INSIGHT_TENANT_ID=example-tenant
    source "{ROOT}/lib/reconcile.sh"
    {STUBS}
    cluster() {{ python3 "{tmp_path / "kubectl.py"}" "{store}" "$@"; }}
    kubectl() {{ cluster "$@"; }}
    argo_apply_cronworkflow() {{ :; }}
    reconcile_record_catalog() {{ :; }}
    reconcile_definitions() {{ printf 'noop\t{bump}\texample-definition\n'; }}
    reconcile_connections() {{ printf 'created\texample-connection\n'; }}
    {overrides}
    for _ in {{1..{count}}}; do
      _reconcile_one_connector example-connector "{tmp_path}" 1 nocode '' "{PARAMETERS["dbt_select"]}" \\
        bronze_example main example-secret 0 0 '' '' example-workspace
    done
    """
    env = {key: value for key, value in os.environ.items() if not key.startswith("CONNECTOR_SCHEDULES_DB_")}
    env["PATH"] = f"{Path(sys.executable).parent}{os.pathsep}{env['PATH']}"
    return subprocess.run(["bash", "-c", script], env=env, capture_output=True, text=True, check=False).stdout


def submitted(tmp_path: Path) -> list[str]:
    workflows = json.loads((tmp_path / "workflows.json").read_text(encoding="utf-8"))
    return [name for each in workflows if (name := each["metadata"]["name"]).startswith("example-new-")]


def levels_that_name(waiting: str, log: str) -> list[str]:
    return [
        entry["level"] for entry in map(json.loads, log.splitlines()) if f"Workflow {waiting} waits" in entry["msg"]
    ]


@pytest.mark.parametrize(
    "status",
    [None, {"phase": "Pending"}, pipeline("Pending")],
    ids=["not-seen-by-argo", "pending", "waits-for-the-mutex"],
)
def test_no_sync_is_submitted_behind_one_that_waits(tmp_path: Path, status: dict[str, Any] | None) -> None:
    log = passes(tmp_path, [workflow(pipeline("Running"), name="example-executing"), workflow(status)])

    assert submitted(tmp_path) == [], log
    assert levels_that_name("example-earlier", log) == ["info"], log


@pytest.mark.parametrize(
    "other",
    [
        workflow(pipeline("Running")),
        workflow(pipeline("Running", step="Pending")),
        workflow(pipeline("Pending"), tenant="example-other-tenant"),
        workflow(pipeline("Pending"), connector="example-other-connector"),
        workflow({"phase": "Pending"}, completed="true"),
    ],
    ids=["executes", "executes-and-a-step-waits", "other-tenant", "other-connector", "completed"],
)
def test_a_sync_is_submitted_when_no_run_of_the_instance_waits(tmp_path: Path, other: dict[str, Any]) -> None:
    log = passes(tmp_path, [other])

    assert submitted(tmp_path) == ["example-new-1"], log


@pytest.mark.parametrize(
    "different",
    [
        {"connection_name": "example-other-connection"},
        {"insight_source_id": "second"},
        {"data_source": "example-other-connector"},
        {"dbt_select": "tag:earlier"},
        {"dbt_select_staging": "tag:earlier"},
    ],
    ids=lambda different: next(iter(different)),
)
def test_a_sync_is_submitted_behind_a_run_with_other_parameters(tmp_path: Path, different: dict[str, str]) -> None:
    log = passes(tmp_path, [workflow(pipeline("Pending"), parameters=different)])

    assert submitted(tmp_path) == ["example-new-1"], log


def test_a_waiting_run_without_the_value_of_an_empty_parameter_blocks_the_next_one(tmp_path: Path) -> None:
    waiting = workflow(pipeline("Pending"))
    for parameter in waiting["spec"]["arguments"]["parameters"]:
        if not parameter["value"]:
            del parameter["value"]

    log = passes(tmp_path, [waiting])

    assert submitted(tmp_path) == [], log


def test_later_passes_add_no_run_to_the_queue(tmp_path: Path) -> None:
    log = passes(tmp_path, [workflow(pipeline("Running"))], count=3)

    assert submitted(tmp_path) == ["example-new-1"], log


def test_a_full_refresh_is_submitted_behind_a_plain_run_that_waits(tmp_path: Path) -> None:
    log = passes(tmp_path, [workflow(pipeline("Pending"))], bump="major")

    assert submitted(tmp_path) == ["example-new-1"], log
    created = json.loads((tmp_path / "workflows.json").read_text(encoding="utf-8"))[-1]
    assert {"name": "dbt_full_refresh", "value": "true"} in created["spec"]["arguments"]["parameters"]


def test_no_plain_run_is_submitted_behind_a_full_refresh_that_waits(tmp_path: Path) -> None:
    passes(tmp_path, [], bump="major")
    full_refresh = json.loads((tmp_path / "workflows.json").read_text(encoding="utf-8"))

    log = passes(tmp_path, full_refresh)

    assert submitted(tmp_path) == ["example-new-0"], log
    assert levels_that_name("example-new-0", log) == ["info"], log


def test_a_blocked_sync_names_the_upgrade_pause_or_tenant_suspension(tmp_path: Path) -> None:
    log = passes(tmp_path, [], overrides="argo_submit_sync_trigger() { return 3; }")

    assert submitted(tmp_path) == [], log
    assert "An upgrade pause or a tenant suspension blocks the one-shot sync." in log


def test_an_unreadable_queue_submits_no_sync_and_reports_the_failure(tmp_path: Path) -> None:
    unreadable = """
    kubectl() {
      [[ "$*" != *' get workflows.argoproj.io '* ]] || { printf 'example refusal\n' >&2; return 1; }
      cluster "$@"
    }
    """

    log = passes(tmp_path, [], overrides=unreadable)

    assert submitted(tmp_path) == [], log
    assert (
        "Submit of the one-shot sync for instance main failed. This pass starts no sync. Reason: example refusal" in log
    )


def test_a_dry_run_announces_the_sync_of_a_refreshed_catalog(tmp_path: Path) -> None:
    refreshes = """
    export RECONCILE_DRY_RUN=1
    reconcile_connections() { printf 'noop\texample-connection\tcatalog:earlier\n'; }
    reconcile_refresh_catalog() { :; }
    """

    log = passes(tmp_path, [], overrides=refreshes)

    assert submitted(tmp_path) == [], log
    assert log.count("would trigger a one-shot sync") == 1, log
