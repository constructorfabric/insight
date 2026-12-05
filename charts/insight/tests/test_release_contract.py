"""The install shows its own release: the umbrella publishes Chart.yaml's
`version` and `appVersion`, and the SPA's pod reads them from a mount an
upgrade refreshes without restarting it.

Run: pytest charts/insight/tests
"""

from __future__ import annotations

import json
import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]
RELEASE = "contract"


@pytest.fixture(scope="module")
def manifests() -> dict[tuple[str, str], dict]:
    subprocess.run(["helm", "dependency", "build", str(CHART), "--skip-refresh"], check=True, capture_output=True)
    result = subprocess.run(
        ["helm", "template", RELEASE, str(CHART), "-f", str(CHART / "tests/values.yaml")],
        check=True,
        capture_output=True,
        text=True,
    )
    return {(doc["kind"], doc["metadata"]["name"]): doc for doc in yaml.safe_load_all(result.stdout) if doc}


def test_release_file_carries_the_chart_version_and_build(manifests: dict[tuple[str, str], dict]) -> None:
    chart = yaml.safe_load((CHART / "Chart.yaml").read_text())

    release = json.loads(manifests["ConfigMap", f"{RELEASE}-release"]["data"]["release.json"])

    assert release == {"version": chart["version"], "build": chart["appVersion"]}


def test_frontend_mounts_the_release_as_an_optional_directory(manifests: dict[tuple[str, str], dict]) -> None:
    pod = manifests["Deployment", f"{RELEASE}-frontend"]["spec"]["template"]["spec"]
    volumes = [v for v in pod["volumes"] if v.get("configMap", {}).get("name") == f"{RELEASE}-release"]
    assert len(volumes) == 1, "the frontend should mount the umbrella's release ConfigMap exactly once"
    volume = volumes[0]

    mounts = [m for c in pod["containers"] for m in c["volumeMounts"] if m["name"] == volume["name"]]

    assert volume["configMap"].get("optional") is True, "a standalone frontend install has no release ConfigMap"
    assert mounts == [{"name": volume["name"], "mountPath": "/usr/share/nginx/html/release", "readOnly": True}], (
        "a subPath mount never refreshes, so it would keep the old release after an upgrade"
    )
