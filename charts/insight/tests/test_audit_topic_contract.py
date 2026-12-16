from __future__ import annotations

import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]
RETENTION_KEY = "APP__gears__authenticator__config__audit__retention_ms"
REPLICATION_KEY = "APP__gears__authenticator__config__audit__replication_factor"


def render(*overrides: str) -> subprocess.CompletedProcess[str]:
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
    return subprocess.run(command, capture_output=True, text=True, timeout=60, check=False)


def authenticator_config(*overrides: str) -> dict[str, str]:
    result = render(*overrides)
    assert result.returncode == 0, result.stderr
    secret = next(
        doc
        for doc in yaml.safe_load_all(result.stdout)
        if doc and doc["kind"] == "Secret" and doc["metadata"]["name"] == "insight-authenticator-config"
    )
    return secret["stringData"]


@pytest.mark.parametrize(
    ("overrides", "retention", "replication"),
    [
        ((), "86400000", "1"),
        (("audit.topicRetentionMs=604800000", "audit.topicReplicationFactor=3"), "604800000", "3"),
        (("audit.topicRetentionMs=0",), "0", "1"),
    ],
)
def test_the_audit_topic_settings_come_from_values(
    overrides: tuple[str, ...], retention: str, replication: str
) -> None:
    config = authenticator_config(*overrides)
    assert (config[RETENTION_KEY], config[REPLICATION_KEY]) == (retention, replication), f"overrides: {overrides!r}"


@pytest.mark.parametrize(
    "override", ["audit.topicReplicationFactor=0", "audit.topicRetentionMs=-1", "audit.topicPartitions=3"]
)
def test_the_schema_refuses_bad_audit_topic_settings(override: str) -> None:
    result = render(override)
    assert result.returncode != 0, f"should refuse: {override}"
