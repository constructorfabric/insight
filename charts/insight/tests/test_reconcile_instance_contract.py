from __future__ import annotations

import json
import re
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


def test_instance_run_passes_each_parameter_as_one_argument_without_a_shell(chart: dict[tuple[str, str], dict]) -> None:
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


def create_rules(chart: dict[tuple[str, str], dict]) -> list[str]:
    policy = chart["ValidatingAdmissionPolicy", "contract-connectors-workflows.default"]["spec"]
    rules = [" ".join(rule["expression"].split()) for rule in policy["validations"]]
    return [rule for rule in rules if rule.startswith("request.operation != 'CREATE' || ")]


def test_connectors_may_create_a_reconcile_run_only_in_its_approved_shape(chart: dict[tuple[str, str], dict]) -> None:
    (reconcile,) = (rule for rule in create_rules(chart) if "variables.template != " in rule)

    assert reconcile.startswith(
        "request.operation != 'CREATE' || variables.template != {'name': 'reconcile-instance'} || ("
    )
    for clause in (
        "object.spec.all(field, field in ['workflowTemplateRef', 'ttlStrategy', 'arguments'])",
        "object.spec.ttlStrategy == {'secondsAfterCompletion': 86400}",
        "object.spec.arguments == {'parameters': variables.parameters}",
        "object.?status.orValue({}) == {}",
        "size(variables.parameters) == 3",
        "p == {'name': p.name, 'value': p.value}",
        "variables.parameters.exists_one(candidate, candidate.name == p.name)",
        (
            "(p.name == 'tenant' ? p.value.matches('^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$') :"
            " p.name in ['connector', 'source_id'] && p.value.matches('^[a-z0-9][a-z0-9-]*$'))"
        ),
    ):
        assert clause in reconcile, f"the reconcile shape should require: {clause}"


@pytest.mark.parametrize(
    ("value", "admitted"),
    [
        ("github", True),
        ("main", True),
        ("jira-2", True),
        ("--no-gc", False),
        ("-x", False),
        ("", False),
        ("Main", False),
    ],
)
def test_a_reconcile_run_admits_no_connector_or_source_id_that_reads_as_an_option(
    chart: dict[tuple[str, str], dict], value: str, admitted: bool
) -> None:
    (reconcile,) = (rule for rule in create_rules(chart) if "variables.template != " in rule)
    (pattern,) = re.findall(r"p.name in \['connector', 'source_id'\] && p.value.matches\('([^']+)'\)", reconcile)

    assert bool(re.search(pattern, value)) is admitted, f"{value!r} should be {'admitted' if admitted else 'refused'}"


def test_the_policy_admits_the_reconcile_run_that_the_service_builds(chart: dict[tuple[str, str], dict]) -> None:
    fixture = CHART.parents[1] / "src/backend/services/connectors/helm/tests/reconcile-run.json"
    run = json.loads(fixture.read_text())
    spec = run["spec"]
    (reconcile,) = (rule for rule in create_rules(chart) if "variables.template != " in rule)
    (fields,) = re.findall(r"object.spec.all\(field, field in (\[[^]]+\])\)", reconcile)
    (ttl,) = re.findall(r"object.spec.ttlStrategy == \{'secondsAfterCompletion': (\d+)\}", reconcile)
    patterns = {}
    for names, pattern in re.findall(r"p.name (?:==|in) (\S[^?&]*) (?:\?|&&) p.value.matches\('([^']+)'\)", reconcile):
        patterns |= dict.fromkeys(re.findall(r"'(\w+)'", names), pattern)

    assert run.get("status", {}) == {}, f"the policy refuses the status {run['status']}"
    refused = spec.keys() - set(re.findall(r"'(\w+)'", fields))
    assert not refused, f"the policy refuses the spec fields {refused}"
    assert spec["workflowTemplateRef"] == {"name": INSTANCE[1]}, "should run the reconcile template"
    assert spec["ttlStrategy"] == {"secondsAfterCompletion": int(ttl)}, f"the policy admits only the TTL {ttl}"
    assert spec["arguments"].keys() == {"parameters"}, f"the policy refuses the arguments {spec['arguments']}"
    parameters = spec["arguments"]["parameters"]
    sent = sorted(parameter["name"] for parameter in parameters)
    assert sent == sorted(patterns), f"the policy admits only the parameters {sorted(patterns)}"
    for parameter in parameters:
        assert parameter.keys() == {"name", "value"}, f"the policy refuses the keys of {parameter}"
        assert re.search(patterns[parameter["name"]], parameter["value"]), f"the policy refuses {parameter}"


def test_every_workflow_that_is_not_a_reconcile_run_keeps_the_ingestion_rules(
    chart: dict[tuple[str, str], dict],
) -> None:
    rules = create_rules(chart)
    ingestion = [rule for rule in rules if "variables.template != " not in rule]

    assert len(ingestion) == 2
    for rule in ingestion:
        assert rule.startswith(
            "request.operation != 'CREATE' || variables.template == {'name': 'reconcile-instance'} || ("
        )
    assert "object.spec.workflowTemplateRef == {'name': 'ingestion-pipeline'}" in ingestion[0]
    policy = chart["ValidatingAdmissionPolicy", "contract-connectors-workflows.default"]["spec"]
    assert {"name": "template", "expression": "object.spec.?workflowTemplateRef.orValue({})"} in policy["variables"]


def test_connectors_may_delete_only_a_reconcile_run(chart: dict[tuple[str, str], dict]) -> None:
    policy = chart["ValidatingAdmissionPolicy", "contract-connectors-workflows.default"]["spec"]
    rules = [" ".join(rule["expression"].split()) for rule in policy["validations"]]
    others = [rule for rule in rules if not rule.startswith("request.operation != 'DELETE' || ")]

    assert "DELETE" in policy["matchConstraints"]["resourceRules"][0]["operations"]
    assert (
        "request.operation != 'DELETE' || "
        "oldObject.spec.?workflowTemplateRef.orValue({}) == {'name': 'reconcile-instance'}"
    ) in rules
    for rule in others:
        assert rule.startswith(("request.operation != 'CREATE' || ", "request.operation != 'UPDATE' || ")), (
            f"should pass a DELETE before it reads the absent object: {rule}"
        )


def test_every_reconcile_pod_reads_the_connector_secrets_namespace(chart: dict[tuple[str, str], dict]) -> None:
    pods = {INSTANCE: chart[INSTANCE]["spec"], TICK: chart[TICK]["spec"]["workflowSpec"]}

    for kind, pod in pods.items():
        (run,) = pod["templates"]
        assert run["container"]["command"][-1].endswith("reconcile-connectors/main.sh"), kind
        assert {"name": "CONNECTOR_SECRETS_NAMESPACE", "value": "default-connector-secrets"} in run["container"][
            "env"
        ], f"{kind} should read the connector Secrets of its app namespace"


@pytest.mark.parametrize("override", [[], ["--set", "fullnameOverride=example-insight"]], ids=["release", "override"])
def test_the_connectors_service_reads_the_reconcile_cronworkflow_that_the_chart_renders(override: list[str]) -> None:
    chart = render(*override)
    (tick,) = (name for kind, name in chart if kind == "CronWorkflow" and name.endswith("-reconcile-loop"))
    (container,) = chart["Deployment", "contract-connectors"]["spec"]["template"]["spec"]["containers"]

    assert {"name": "APP__gears__connectors__config__reconcile_workflow_name", "value": tick} in container["env"]
