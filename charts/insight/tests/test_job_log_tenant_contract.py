"""Every step of a background job names the install tenant in its logs.

A step gets the tenant as INSIGHT_TENANT_ID, which the Python logger and the
reconcile logger stamp on each line as `tenant_id`. Its pod carries the tenant
label, so the log collector can label lines the step does not write itself
(dbt, shell). Both come from `authenticator.oidc.defaultTenantId`.

Run: pytest charts/insight/tests
"""

from __future__ import annotations

import json
import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]

TENANT_A = "0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7a"
TENANT_B = "0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7b"
TENANT_KEY = "authenticator.oidc.defaultTenantId"
TENANT_LABEL = "insight.cyberfabric.com/tenant"

KEYCLOAK = [
    "--set", "keycloakConfig.enabled=true",
    "--set", "keycloakConfig.url=https://kc.example.test",
]  # fmt: skip

#: Workflows whose steps write the shared JSON log lines.
LOGGING_STEPS = [
    "templates/ingestion/airbyte-sync.yaml",
    "templates/ingestion/connector-checks.yaml",
    "templates/ingestion/data-quality-test.yaml",
    "templates/ingestion/dbt-run.yaml",
    "templates/ingestion/reconcile-cron.yaml",
]

#: Workflows whose pods carry the tenant label.
LABELLED = [
    *LOGGING_STEPS,
    "templates/ingestion/data-quality-cron.yaml",
    "templates/ingestion/identity-seed-run.yaml",
    "templates/ingestion/ingestion-pipeline.yaml",
]


@pytest.fixture(scope="session")
def chart_dependencies() -> None:
    result = subprocess.run(
        ["helm", "dependency", "update", str(CHART)], capture_output=True, text=True, timeout=300, check=False
    )
    assert result.returncode == 0, result.stderr


def _render(template: str, tenant: str) -> list[dict]:
    result = subprocess.run(
        [
            "helm", "template", "contract-test", str(CHART),
            "--values", str(CHART / "tests" / "values.yaml"),
            *KEYCLOAK, "--set", f"{TENANT_KEY}={tenant}",
            "--show-only", template,
        ],
        capture_output=True, text=True, timeout=300, check=False,
    )  # fmt: skip
    assert result.returncode == 0, result.stderr
    return [document for document in yaml.safe_load_all(result.stdout) if document]


def _workflow_spec(document: dict) -> dict:
    spec = document["spec"]
    return spec.get("workflowSpec", spec)


def _steps(document: dict) -> list[tuple[str, dict]]:
    steps = []
    for template in _workflow_spec(document).get("templates") or []:
        for kind in ("container", "script"):
            if kind in template:
                steps.append((template["name"], template[kind]))
    return steps


def _tenant_env(step: dict) -> set[str]:
    return {entry.get("value", "") for entry in step.get("env") or [] if entry.get("name") == "INSIGHT_TENANT_ID"}


@pytest.mark.parametrize("template", LOGGING_STEPS)
@pytest.mark.parametrize(("own", "other"), [(TENANT_A, TENANT_B), (TENANT_B, TENANT_A)])
def test_every_step_gets_the_install_tenant_and_no_other(
    chart_dependencies: None, template: str, own: str, other: str
) -> None:
    documents = _render(template, own)

    steps = []
    for document in documents:
        steps += _steps(document)
    assert steps, f"{template} renders no step"
    for name, step in steps:
        assert _tenant_env(step) == {own}, f"{template} step {name} should get only {own}"
    assert other not in yaml.safe_dump_all(documents)


@pytest.mark.parametrize("template", LABELLED)
@pytest.mark.parametrize(("own", "other"), [(TENANT_A, TENANT_B), (TENANT_B, TENANT_A)])
def test_every_job_pod_carries_the_install_tenant_label(
    chart_dependencies: None, template: str, own: str, other: str
) -> None:
    documents = _render(template, own)

    labels = [(_workflow_spec(document).get("podMetadata") or {}).get("labels") or {} for document in documents]
    assert labels, f"{template} renders no workflow"
    assert all(label.get(TENANT_LABEL) == own for label in labels), f"{template} should label pods {own}: {labels!r}"
    assert other not in yaml.safe_dump_all(documents)


TWO_TENANTS = CHART.parents[1] / "deploy/compose/keycloak/tests/two-tenants.values.yaml"
LISTED_A = "aaaaaaaa-0000-4000-8000-00000000000a"
LISTED_B = "bbbbbbbb-0000-4000-8000-00000000000b"
DATA_QUALITY_STEPS = ["templates/ingestion/connector-checks.yaml", "templates/ingestion/data-quality-test.yaml"]


def _known_tenants(template: str, extra: list[str]) -> list[set[str]]:
    result = subprocess.run(
        [
            "helm", "template", "contract-test", str(CHART),
            "--values", str(CHART / "tests" / "values.yaml"),
            *KEYCLOAK, "--set", f"{TENANT_KEY}={TENANT_A}", *extra,
            "--show-only", template,
        ],
        capture_output=True, text=True, timeout=300, check=False,
    )  # fmt: skip
    assert result.returncode == 0, result.stderr

    lists = []
    for document in yaml.safe_load_all(result.stdout):
        for _, step in _steps(document or {}):
            lists += [set(json.loads(e["value"])) for e in step.get("env") or [] if e.get("name") == "INSIGHT_TENANTS"]
    return lists


@pytest.mark.parametrize("template", DATA_QUALITY_STEPS)
@pytest.mark.parametrize(
    ("extra", "expected"),
    [
        (["--set", f"tenants[0].tenantId={TENANT_A}"], {TENANT_A}),
        (["--values", str(TWO_TENANTS)], {TENANT_A, LISTED_A, LISTED_B}),
    ],
    ids=["one-listed-tenant", "two-listed-tenants"],
)
def test_data_quality_steps_get_every_tenant_of_the_install(
    chart_dependencies: None, template: str, extra: list[str], expected: set[str]
) -> None:
    assert _known_tenants(template, extra) == [expected], template
