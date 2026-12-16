from __future__ import annotations

import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]
SECRET_EMITTERS = {
    "insight-authenticator-config": "authenticator",
    "insight-identity-resolution-config": "identity_resolution",
    "insight-analytics-config": "analytics",
}
CONNECTORS_CONFIG = "contract-test-connectors-gears-config"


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


def audit_settings(*overrides: str) -> dict[str, tuple[str, str, str]]:
    """(brokers, retention_ms, replication_factor) of each audit emitter."""
    result = render(*overrides)
    assert result.returncode == 0, result.stderr
    docs = [doc for doc in yaml.safe_load_all(result.stdout) if doc]
    settings: dict[str, tuple[str, str, str]] = {}
    for doc in docs:
        name = doc["metadata"]["name"]
        if doc["kind"] == "Secret" and name in SECRET_EMITTERS:
            prefix = f"APP__gears__{SECRET_EMITTERS[name]}__config__audit__"
            env = doc["stringData"]
            settings[name] = (env[f"{prefix}brokers"], env[f"{prefix}retention_ms"], env[f"{prefix}replication_factor"])
        if doc["kind"] == "ConfigMap" and name == CONNECTORS_CONFIG:
            audit = yaml.safe_load(doc["data"]["insight.yaml"])["gears"]["connectors"]["config"]["audit"]
            settings[name] = (audit["brokers"], str(audit["retention_ms"]), str(audit["replication_factor"]))
    return settings


@pytest.mark.parametrize(
    ("overrides", "retention", "replication"),
    [
        ((), "86400000", "1"),
        (("audit.topicRetentionMs=604800000", "audit.topicReplicationFactor=3"), "604800000", "3"),
        (("audit.topicRetentionMs=0",), "0", "1"),
    ],
)
def test_every_emitter_gets_the_brokers_and_topic_settings_from_values(
    overrides: tuple[str, ...], retention: str, replication: str
) -> None:
    settings = audit_settings("redpanda.brokers=redpanda.example:9092", *overrides)
    expected = {
        name: ("redpanda.example:9092", retention, replication) for name in [*SECRET_EMITTERS, CONNECTORS_CONFIG]
    }
    assert settings == expected, f"overrides: {overrides!r}"


@pytest.mark.parametrize(
    "override", ["audit.topicReplicationFactor=0", "audit.topicRetentionMs=-1", "audit.topicPartitions=3"]
)
def test_the_schema_refuses_bad_audit_topic_settings(override: str) -> None:
    result = render(override)
    assert result.returncode != 0, f"should refuse: {override}"
