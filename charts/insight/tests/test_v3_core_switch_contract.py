from __future__ import annotations

import shutil
import subprocess
from pathlib import Path

import pytest
import yaml
from gitops_compose import GITOPS_VALUES, compose_secrets

CHART = Path(__file__).resolve().parents[1]
CORE_SECRET = "insight-v3-core-config"
TWO_TENANTS = CHART.parents[1] / "deploy/compose/keycloak/tests/two-tenants.values.yaml"


def render(*overrides: str) -> str:
    return subprocess.run(
        ["helm", "template", "contract", str(CHART), "-f", str(CHART / "tests/values.yaml"), *overrides],
        check=True, capture_output=True, text=True, timeout=120,
    ).stdout  # fmt: skip


def v3_core_deployments(manifests: str) -> list[str]:
    return [
        doc["metadata"]["name"]
        for doc in yaml.safe_load_all(manifests)
        if doc
        and doc["kind"] == "Deployment"
        and doc["metadata"].get("labels", {}).get("app.kubernetes.io/name") == "insight-v3-core"
    ]


def test_an_install_with_no_switch_deploys_insight_v3_core_behind_the_gateway() -> None:
    manifests = render()

    assert v3_core_deployments(manifests) == ["contract-v3-core"]
    assert "prefix: /api/v3" in manifests


def test_an_install_that_turns_the_switch_off_has_no_insight_v3_core() -> None:
    manifests = render("--set", "global.insightV3Core.deploy=false")

    assert v3_core_deployments(manifests) == []
    assert "prefix: /api/v3" not in manifests


@pytest.mark.skipif(shutil.which("yq") is None, reason="compose-app-secrets.sh needs yq")
@pytest.mark.parametrize(("switch", "composed"), [(None, True), (True, True), (False, False)])
def test_the_gitops_script_composes_the_v3_core_config_unless_the_switch_is_false(
    switch: bool | None, composed: bool, tmp_path: Path
) -> None:
    tenants = yaml.safe_load(TWO_TENANTS.read_text())["tenants"]
    values = {**GITOPS_VALUES, "tenants": tenants, "insightV3Core": {"existingSecret": CORE_SECRET}}
    if switch is not None:
        values["global"] = {"insightV3Core": {"deploy": switch}}

    assert (CORE_SECRET in compose_secrets(values, tmp_path)) is composed
