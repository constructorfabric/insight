"""The harness runs the CDK version that Airbyte uses to execute the manifests.

The declarative-connector Dockerfile uses that same image pin.
"""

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
    tag, _ = _runtime_major_7_image()
    return tag


def _runtime_major_7_image() -> tuple[str, str]:
    match = re.search(
        r"\(\s*7\s*,\s*'([0-9.]+)'\s*,\s*'(sha256:[0-9a-f]+)'",
        _RUNTIME_SEED.read_text(),
    )
    assert match, f"{_RUNTIME_SEED.name} has no image pin for major version 7"
    return match.group(1), match.group(2)


def _dockerfile_pin() -> tuple[str, str]:
    dockerfile = _REPO / "src/ingestion/tools/declarative-connector/Dockerfile"
    match = re.search(
        r"^ARG BASE_IMAGE=airbyte/source-declarative-manifest:([0-9.]+)@(sha256:[0-9a-f]+)\s*$",
        dockerfile.read_text(),
        re.MULTILINE,
    )
    assert match, "the declarative-connector Dockerfile must pin one tag and one digest"
    return match.group(1), match.group(2)


def test_the_harness_cdk_equals_the_runtime_image() -> None:
    harness = _harness_pin()
    runtime = _runtime_major_7()

    assert harness == runtime, (
        f"the harness runs airbyte-cdk {harness}, the runtime image is "
        f"source-declarative-manifest:{runtime}; change both together"
    )


def test_the_dockerfile_pin_equals_the_runtime_image() -> None:
    tag, digest = _dockerfile_pin()
    runtime_tag, runtime_digest = _runtime_major_7_image()

    assert (tag, digest) == (runtime_tag, runtime_digest), (
        f"the Dockerfile pins source-declarative-manifest:{tag}@{digest}, "
        f"the runtime image is {runtime_tag}@{runtime_digest}; change both together"
    )
