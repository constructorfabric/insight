from __future__ import annotations

import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]
FLAG_KEY = "APP__gears__authenticator__config__token_login_enabled"


def authenticator_config(*overrides: str) -> dict[str, str]:
    command = [
        "helm",
        "template",
        "contract-test",
        str(CHART),
        "--namespace",
        "synthetic",
        "-f",
        str(CHART / "tests/values.yaml"),
    ]
    for override in overrides:
        command += ["--set", override]
    result = subprocess.run(command, capture_output=True, text=True, timeout=60, check=False)
    assert result.returncode == 0, result.stderr
    secret = next(
        doc
        for doc in yaml.safe_load_all(result.stdout)
        if doc and doc["kind"] == "Secret" and doc["metadata"]["name"] == "insight-authenticator-config"
    )
    return secret["stringData"]


@pytest.mark.parametrize(
    ("overrides", "expected"),
    [
        ((), None),
        (("authenticator.tokenLoginEnabled=false",), None),
        (("authenticator.tokenLoginEnabled=true",), "true"),
    ],
)
def test_token_login_reaches_the_authenticator_only_when_enabled(
    overrides: tuple[str, ...], expected: str | None
) -> None:
    assert authenticator_config(*overrides).get(FLAG_KEY) == expected, f"overrides: {overrides!r}"
