"""The harness runs the CDK version that Airbyte uses to execute the manifests."""

from __future__ import annotations

import re
from pathlib import Path

_HARNESS = Path(__file__).resolve().parents[1]
_REPO = _HARNESS.parents[3]
_RUNTIME_SEED = _REPO / "deploy/gitops/environments/local/airbyte-manifest-versions.sql"


def _harness_pin() -> str:
    match = re.search(r'"airbyte-cdk==([0-9.]+)"', (_HARNESS / "pyproject.toml").read_text())
    assert match, "pyproject.toml must pin airbyte-cdk to one exact version"
    return match.group(1)


def _runtime_major_7() -> str:
    match = re.search(r"\(\s*7\s*,\s*'([0-9.]+)'", _RUNTIME_SEED.read_text())
    assert match, f"{_RUNTIME_SEED.name} has no row for major version 7"
    return match.group(1)


def test_the_harness_cdk_equals_the_runtime_image() -> None:
    harness = _harness_pin()
    runtime = _runtime_major_7()

    assert harness == runtime, (
        f"the harness runs airbyte-cdk {harness}, the runtime image is "
        f"source-declarative-manifest:{runtime}; change both together"
    )
