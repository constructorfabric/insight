from __future__ import annotations

import shutil
import subprocess
from pathlib import Path

import pytest
import yaml
from gitops_compose import GITOPS_VALUES, compose_secrets

CHART = Path(__file__).resolve().parents[1]
SECRET_EMITTERS = {
    "insight-authenticator-config": "authenticator",
    "insight-identity-resolution-config": "identity_resolution",
    "insight-analytics-config": "analytics",
}
CONNECTORS_CONFIG = "contract-test-connectors-gears-config"
PLATFORM_CONFIG = "contract-test-platform"
V3_AUDIT = "APP__gears__insight_v3_core__config__audit__"
TWO_TENANTS = CHART.parents[1] / "deploy/compose/keycloak/tests/two-tenants.values.yaml"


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


def secret_audit(name: str, env: dict[str, str]) -> tuple[str, str, str]:
    prefix = f"APP__gears__{SECRET_EMITTERS[name]}__config__audit__"
    return (
        env.get(f"{prefix}brokers", ""),
        env.get(f"{prefix}retention_ms", ""),
        env.get(f"{prefix}replication_factor", ""),
    )


def audit_settings(*overrides: str) -> dict[str, tuple[str, str, str]]:
    """(brokers, retention_ms, replication_factor) of each audit emitter."""
    result = render(*overrides)
    assert result.returncode == 0, result.stderr
    docs = [doc for doc in yaml.safe_load_all(result.stdout) if doc]
    settings: dict[str, tuple[str, str, str]] = {}
    for doc in docs:
        name = doc["metadata"]["name"]
        if doc["kind"] == "Secret" and name in SECRET_EMITTERS:
            settings[name] = secret_audit(name, doc["stringData"])
        if doc["kind"] == "ConfigMap" and name == CONNECTORS_CONFIG:
            audit = yaml.safe_load(doc["data"]["insight.yaml"])["gears"]["connectors"]["config"]["audit"]
            settings[name] = (audit["brokers"], str(audit["retention_ms"]), str(audit["replication_factor"]))
        if doc["kind"] == "ConfigMap" and name == PLATFORM_CONFIG and f"{V3_AUDIT}brokers" in doc["data"]:
            data = doc["data"]
            settings[name] = (
                data[f"{V3_AUDIT}brokers"],
                data[f"{V3_AUDIT}retention_ms"],
                data[f"{V3_AUDIT}replication_factor"],
            )
    return settings


@pytest.mark.parametrize(
    ("overrides", "retention", "replication"),
    [
        ((), "604800000", "1"),
        (("audit.topicRetentionMs=2592000000", "audit.topicReplicationFactor=3"), "2592000000", "3"),
        (("audit.topicRetentionMs=0",), "0", "1"),
    ],
)
def test_every_emitter_gets_the_brokers_and_topic_settings_from_values(
    overrides: tuple[str, ...], retention: str, replication: str
) -> None:
    settings = audit_settings("redpanda.brokers=redpanda.example:9092", "global.insightV3Core.deploy=true", *overrides)
    expected = {
        name: ("redpanda.example:9092", retention, replication)
        for name in [*SECRET_EMITTERS, CONNECTORS_CONFIG, PLATFORM_CONFIG]
    }
    assert settings == expected, f"overrides: {overrides!r}"


@pytest.mark.parametrize(
    "override", ["audit.topicReplicationFactor=0", "audit.topicRetentionMs=-1", "audit.topicPartitions=3"]
)
def test_the_schema_refuses_bad_audit_topic_settings(override: str) -> None:
    result = render(override)
    assert result.returncode != 0, f"should refuse: {override}"


@pytest.mark.skipif(shutil.which("yq") is None, reason="compose-app-secrets.sh needs yq")
@pytest.mark.parametrize(
    ("audit", "retention", "replication"),
    [({}, "604800000", "1"), ({"topicRetentionMs": 2592000000, "topicReplicationFactor": 3}, "2592000000", "3")],
)
def test_in_gitops_mode_every_emitter_gets_the_brokers_and_topic_settings(
    audit: dict, retention: str, replication: str, tmp_path: Path
) -> None:
    brokers = "redpanda.example:9092"
    tenants = yaml.safe_load(TWO_TENANTS.read_text())["tenants"]
    values = {**GITOPS_VALUES, "tenants": tenants, "redpanda": {"brokers": brokers}, "audit": audit}
    secrets = compose_secrets(values, tmp_path)
    settings = {name: secret_audit(name, secrets.get(name, {})) for name in SECRET_EMITTERS}
    settings[CONNECTORS_CONFIG] = audit_settings(
        "credentials.autoGenerate=false",
        f"redpanda.brokers={brokers}",
        *(f"audit.{key}={value}" for key, value in audit.items()),
    )[CONNECTORS_CONFIG]

    expected = {name: (brokers, retention, replication) for name in [*SECRET_EMITTERS, CONNECTORS_CONFIG]}
    assert settings == expected, f"audit: {audit!r}"
