from __future__ import annotations

import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]
MIGRATE_HOOKS = {
    "contract-analytics-migrate",
    "contract-authenticator-migrate",
    "contract-clickhouse-migrate",
    "contract-connectors-migrate",
    "contract-identity-resolution-migrate",
}


@pytest.fixture(scope="module")
def hook_jobs() -> dict[str, dict]:
    subprocess.run(["helm", "dependency", "build", str(CHART), "--skip-refresh"], check=True, capture_output=True)
    result = subprocess.run(
        [
            "helm",
            "template",
            "contract",
            str(CHART),
            "-f",
            str(CHART / "tests/values.yaml"),
            "--set",
            "global.insightV3Core.deploy=true,identityResolution.deploy=true",
        ],
        check=True,
        capture_output=True,
        text=True,
    )
    return {
        doc["metadata"]["name"]: doc
        for doc in yaml.safe_load_all(result.stdout)
        if doc and doc["kind"] == "Job" and "helm.sh/hook" in (doc["metadata"].get("annotations") or {})
    }


def test_the_render_carries_every_migrate_hook(hook_jobs: dict[str, dict]) -> None:
    assert MIGRATE_HOOKS <= hook_jobs.keys(), sorted(MIGRATE_HOOKS - hook_jobs.keys())


def test_a_failed_hook_keeps_its_pods_for_the_logs(hook_jobs: dict[str, dict]) -> None:
    """OnFailure restarts in place, and the Job deletes that pod at its backoff limit."""
    wrong = {name: job["spec"]["template"]["spec"].get("restartPolicy") for name, job in hook_jobs.items()}
    assert {name: policy for name, policy in wrong.items() if policy != "Never"} == {}
