"""The toolbox image installs the bullmq version that the scripts package pins.

Dependabot updates pyproject.toml and leaves the Dockerfile pin.
"""

from __future__ import annotations

import re
from pathlib import Path

_SCRIPTS = Path(__file__).resolve().parents[1]
_REPO = _SCRIPTS.parents[2]
_DOCKERFILE = _REPO / "src/ingestion/tools/toolbox/Dockerfile"


def _one_pin(text: str, source: str) -> str:
    matches = re.findall(r'"bullmq==([0-9.]+)"', text)
    assert len(matches) == 1, f"{source} must pin bullmq to one exact version"
    return matches[0]


def _scripts_pin() -> str:
    return _one_pin((_SCRIPTS / "pyproject.toml").read_text(), "pyproject.toml")


def _dockerfile_pin() -> str:
    return _one_pin(_DOCKERFILE.read_text(), "the toolbox Dockerfile")


def test_the_toolbox_bullmq_equals_the_scripts_pin() -> None:
    scripts = _scripts_pin()
    image = _dockerfile_pin()

    assert image == scripts, (
        f"the toolbox Dockerfile pins bullmq {image}, the scripts package pins bullmq {scripts}; change both together"
    )
