from __future__ import annotations

import subprocess
from collections import defaultdict
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]
CONNECTORS_CHART = CHART.parents[1] / "src/backend/services/connectors/helm"
APP_NAMESPACE = "synthetic"
SECRETS_NAMESPACE = f"{APP_NAMESPACE}-connector-secrets"
RECONCILE = "contract-test-reconcile"
CONNECTORS = "contract-test-connectors"
EVERY_SECRET = "*"


def render(chart: Path, *overrides: str) -> list[dict]:
    result = subprocess.run(
        ["helm", "template", "contract-test", str(chart), "--namespace", APP_NAMESPACE, *overrides],
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    return [doc for doc in yaml.safe_load_all(result.stdout) if doc]


@pytest.fixture(scope="module")
def umbrella() -> list[dict]:
    return render(CHART, "-f", str(CHART / "tests/values.yaml"))


@pytest.fixture(scope="module")
def standalone() -> list[dict]:
    return render(CONNECTORS_CHART)


def namespace_of(document: dict) -> str:
    return document["metadata"].get("namespace") or APP_NAMESPACE


def bound_rules(documents: list[dict], account: str, namespace: str) -> list[dict]:
    roles = {(namespace_of(doc), doc["metadata"]["name"]): doc for doc in documents if doc["kind"] == "Role"}
    cluster_roles = {doc["metadata"]["name"]: doc for doc in documents if doc["kind"] == "ClusterRole"}
    granted: list[dict] = []
    for binding in documents:
        if binding["kind"] not in ("RoleBinding", "ClusterRoleBinding"):
            continue
        if binding["kind"] == "RoleBinding" and namespace_of(binding) != namespace:
            continue
        subjects = binding.get("subjects") or []
        if not any(
            s["kind"] == "ServiceAccount" and s["name"] == account and s.get("namespace") == APP_NAMESPACE
            for s in subjects
        ):
            continue
        ref = binding["roleRef"]
        role = cluster_roles.get(ref["name"]) if ref["kind"] == "ClusterRole" else roles.get((namespace, ref["name"]))
        assert role is not None, f"binding {binding['metadata']['name']} names a role the render does not hold"
        granted.extend(role.get("rules") or [])
    return granted


def secret_verbs(documents: list[dict], account: str, namespace: str) -> dict[str, set[str]]:
    verbs: dict[str, set[str]] = defaultdict(set)
    for rule in bound_rules(documents, account, namespace):
        if not {"", "*"} & set(rule.get("apiGroups") or []) or not {"secrets", "*"} & set(rule.get("resources") or []):
            continue
        for name in rule.get("resourceNames") or [EVERY_SECRET]:
            verbs[name] |= set(rule["verbs"])
    return dict(verbs)


def accounts(documents: list[dict]) -> set[str]:
    return {
        subject["name"]
        for doc in documents
        if doc["kind"] in ("RoleBinding", "ClusterRoleBinding")
        for subject in doc.get("subjects") or []
        if subject["kind"] == "ServiceAccount"
    }


MANAGE = {"list", "create", "update", "delete"}


def test_reconcile_only_reads_the_connector_secrets(umbrella: list[dict]) -> None:
    assert secret_verbs(umbrella, RECONCILE, SECRETS_NAMESPACE) == {EVERY_SECRET: {"get", "list"}}


def test_reconcile_can_read_the_connector_secrets_namespace_and_no_other(umbrella: list[dict]) -> None:
    grants: list[tuple[str, str, list[str]]] = []
    for doc in umbrella:
        if doc["kind"] not in ("Role", "ClusterRole") or "reconcile" not in doc["metadata"]["name"]:
            continue
        for rule in doc.get("rules") or []:
            if "namespaces" in (rule.get("resources") or []):
                grants.append((doc["kind"], namespace_of(doc), rule["verbs"]))

    assert grants == [("Role", SECRETS_NAMESPACE, ["get"])], "a missing namespace must not read as an empty listing"


@pytest.mark.parametrize("chart", ["umbrella", "standalone"])
def test_the_connectors_service_manages_the_connector_secrets(chart: str, request: pytest.FixtureRequest) -> None:
    documents = request.getfixturevalue(chart)
    assert secret_verbs(documents, CONNECTORS, SECRETS_NAMESPACE) == {EVERY_SECRET: MANAGE}


@pytest.mark.parametrize(("chart", "expected"), [("umbrella", {"airbyte-auth-secrets": {"get"}}), ("standalone", {})])
def test_the_connectors_service_reads_no_app_secret_but_the_airbyte_reader(
    chart: str, expected: dict[str, set[str]], request: pytest.FixtureRequest
) -> None:
    documents = request.getfixturevalue(chart)
    assert secret_verbs(documents, CONNECTORS, APP_NAMESPACE) == expected


def test_no_other_account_reaches_the_connector_secrets(umbrella: list[dict]) -> None:
    reaching = {account for account in accounts(umbrella) if secret_verbs(umbrella, account, SECRETS_NAMESPACE)}
    assert reaching == {RECONCILE, CONNECTORS}


def containers_running(node: object, script: str) -> list[dict]:
    if isinstance(node, list):
        return [found for item in node for found in containers_running(item, script)]
    if not isinstance(node, dict):
        return []
    runs = "image" in node and script in str([node.get(key) for key in ("command", "args", "source")])
    return [node] if runs else [found for value in node.values() for found in containers_running(value, script)]


def test_every_reconcile_pod_reads_the_connector_secrets_namespace(umbrella: list[dict]) -> None:
    reconcilers = containers_running(umbrella, "reconcile-connectors/main.sh")

    assert reconcilers, "the render runs no reconcile"
    for container in reconcilers:
        env = {item["name"]: item.get("value") for item in container.get("env") or []}
        assert env.get("CONNECTOR_SECRETS_NAMESPACE") == SECRETS_NAMESPACE, container


def sync_account(documents: list[dict]) -> str:
    reconcilers = containers_running(documents, "reconcile-connectors/main.sh")
    (account,) = {
        item["value"]
        for container in reconcilers
        for item in container["env"]
        if item["name"] == "ARGO_SERVICE_ACCOUNT"
    }
    return account


def test_reconcile_runs_syncs_under_the_account_of_the_ingestion_templates(umbrella: list[dict]) -> None:
    (pipeline,) = (
        doc for doc in umbrella if doc["kind"] == "WorkflowTemplate" and doc["metadata"]["name"] == "ingestion-pipeline"
    )

    assert sync_account(umbrella) == pipeline["spec"]["serviceAccountName"]
    assert sync_account(umbrella) != RECONCILE


def test_the_sync_account_reads_no_connector_secret_and_writes_no_workflow(umbrella: list[dict]) -> None:
    account = sync_account(umbrella)
    workflow_verbs = {
        verb
        for rule in bound_rules(umbrella, account, APP_NAMESPACE)
        if {"workflows", "cronworkflows", "*"} & set(rule.get("resources") or [])
        for verb in rule["verbs"]
    }

    namespaces = {APP_NAMESPACE} | {namespace_of(doc) for doc in umbrella}
    granted = {namespace: verbs for namespace in namespaces if (verbs := secret_verbs(umbrella, account, namespace))}

    assert granted == {}
    assert workflow_verbs <= {"get", "list", "watch"}


def test_the_ci_deployer_of_the_test_stand_can_deploy_the_connector_secrets_grants() -> None:
    result = subprocess.run(
        ["helm", "template", "insight", str(CHART), "--namespace", "insight", "-f", str(CHART / "tests/values.yaml")],
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    rendered = [
        doc
        for doc in yaml.safe_load_all(result.stdout)
        if doc and doc["metadata"].get("namespace") == "insight-connector-secrets"
    ]
    manifest = CHART.parents[1] / "deploy/gitops/environments/test-stand/ci-deployer-rbac.yaml"
    deployer = next(
        doc
        for doc in yaml.safe_load_all(manifest.read_text(encoding="utf-8"))
        if doc["kind"] == "Role" and doc["metadata"].get("namespace") == "insight-connector-secrets"
    )
    rules = deployer["rules"]

    names = {doc["metadata"]["name"] for doc in rendered if doc["kind"] in ("Role", "RoleBinding")}
    assert names, "the chart renders no grant in the connector-secrets namespace"
    for kind in ("roles", "rolebindings"):
        assert any(kind in r["resources"] and r["verbs"] == ["create"] for r in rules), kind
        named = next(r for r in rules if kind in r["resources"] and "resourceNames" in r)
        assert set(named["resourceNames"]) == names
    held = {verb for r in rules if "secrets" in r["resources"] for verb in r["verbs"]}
    assert {"get", "patch"} <= {verb for r in rules if "namespaces" in r["resources"] for verb in r["verbs"]}
    for role in (doc for doc in rendered if doc["kind"] == "Role"):
        for rule in role["rules"]:
            assert set(rule["verbs"]) <= held, f"{role['metadata']['name']} grants more than the deployer holds"


def test_the_chart_owns_the_connector_secrets_namespace_of_its_app_namespace(umbrella: list[dict]) -> None:
    namespaces = [doc for doc in umbrella if doc["kind"] == "Namespace"]

    assert [doc["metadata"]["name"] for doc in namespaces] == [SECRETS_NAMESPACE]
    assert namespaces[0]["metadata"]["annotations"]["helm.sh/resource-policy"] == "keep"


def test_the_deploy_leaves_the_connector_secrets_namespace_to_the_chart() -> None:
    result = subprocess.run(
        [
            "make",
            "-n",
            "deploy-insight",
            "bootstrap-namespaces",
            "ENV=test-stand",
            "KUBE_CTX=contract-test",
            "RELEASE=contract-test",
        ],
        cwd=CHART.parents[1] / "deploy/gitops",
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    assert "helm upgrade --install" in result.stdout, result.stdout
    assert "connector-secrets" not in result.stdout, result.stdout
