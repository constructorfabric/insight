from __future__ import annotations

import re
import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]
RELEASE = "contract-test"
WORKFLOW_ACCOUNT = f"{RELEASE}-workflow"
RECONCILE_OBJECTS = {("CronWorkflow", f"{RELEASE}-reconcile-loop"), ("WorkflowTemplate", "reconcile-instance")}


@pytest.fixture(scope="module")
def documents() -> list[dict]:
    subprocess.run(["helm", "dependency", "build", str(CHART), "--skip-refresh"], check=True, capture_output=True)
    result = subprocess.run(
        ["helm", "template", RELEASE, str(CHART), "-f", str(CHART / "tests/values.yaml")],
        capture_output=True,
        text=True,
        timeout=120,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    return [doc for doc in yaml.safe_load_all(result.stdout) if doc]


def workflow_spec(document: dict) -> dict:
    return document["spec"]["workflowSpec"] if document["kind"] == "CronWorkflow" else document["spec"]


def argo_objects(documents: list[dict]) -> list[dict]:
    return [doc for doc in documents if doc["apiVersion"].startswith("argoproj.io/")]


def test_every_account_an_argo_object_names_ships_in_the_same_release(documents: list[dict]) -> None:
    shipped = {doc["metadata"]["name"] for doc in documents if doc["kind"] == "ServiceAccount"}
    for document in argo_objects(documents):
        spec = workflow_spec(document)
        accounts = [spec.get("serviceAccountName")] + [t.get("serviceAccountName") for t in spec["templates"]]
        for account in filter(None, accounts):
            assert account in shipped, f"{document['kind']}/{document['metadata']['name']} runs as {account}"


def test_every_insight_workflow_outside_reconcile_runs_under_the_workflow_account(documents: list[dict]) -> None:
    objects = {(doc["kind"], doc["metadata"]["name"]): doc for doc in argo_objects(documents)}
    assert RECONCILE_OBJECTS <= objects.keys()
    for key, document in objects.items():
        if key in RECONCILE_OBJECTS:
            continue
        assert workflow_spec(document).get("serviceAccountName") == WORKFLOW_ACCOUNT, f"{key} account"


def test_the_release_names_no_hand_made_argo_workflow_account(documents: list[dict]) -> None:
    rendered = yaml.safe_dump_all(documents)

    assert re.search(r"\bargo-workflow\b", rendered) is None


def test_workflow_account_may_only_report_task_results(documents: list[dict]) -> None:
    role = next(doc for doc in documents if doc["kind"] == "Role" and doc["metadata"]["name"] == WORKFLOW_ACCOUNT)
    assert role["rules"] == [
        {"apiGroups": ["argoproj.io"], "resources": ["workflowtaskresults"], "verbs": ["create", "patch"]}
    ]

    bindings = [
        doc
        for doc in documents
        if doc["kind"] in ("RoleBinding", "ClusterRoleBinding")
        and any(s["kind"] == "ServiceAccount" and s["name"] == WORKFLOW_ACCOUNT for s in doc.get("subjects") or [])
    ]
    assert [(b["kind"], b["roleRef"]["kind"], b["roleRef"]["name"]) for b in bindings] == [
        ("RoleBinding", "Role", WORKFLOW_ACCOUNT)
    ]
