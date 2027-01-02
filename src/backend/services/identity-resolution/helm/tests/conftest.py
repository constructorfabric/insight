"""Shared render harness for the Helm contract tests in this directory.

The umbrella must be rendered from a SYNTHETIC values set, never from a
`deploy/gitops/environments/*` overlay: an overlay is free to change what it
enables, and a contract test that follows it stops asserting silently instead
of failing.
"""

from __future__ import annotations

import subprocess
from pathlib import Path

import pytest

HERE = Path(__file__).resolve()
SUBCHART = HERE.parents[1]
REPO_ROOT = HERE.parents[6]
UMBRELLA = REPO_ROOT / "charts" / "insight"

TENANT = "3e1d5a65-434c-95b4-8c1b-eb8f53a39bab"

KEYCLOAK_BROKER = [
    "--set",
    "keycloak.deploy=true",
    "--set",
    "keycloak.admin.existingSecret=kc-admin",
    "--set",
    "keycloak.database.host=m",
    "--set",
    "keycloak.database.username=keycloak",
    "--set",
    "keycloak.database.passwordSecret.name=kc-db",
    "--set",
    "keycloak.database.passwordSecret.key=password",
    "--set",
    "keycloak.hostname=https://x/kc",
    "--set",
    "keycloakConfig.enabled=true",
    "--set",
    "keycloakConfig.url=https://x/kc",
]

UMBRELLA_BASE = [
    "--set",
    "identityResolution.deploy=true",
    "--set",
    "global.insightV3Core.deploy=true",
    "--set",
    "clickhouse.host=ch",
    "--set",
    "clickhouse.username=u",
    "--set",
    "clickhouse.password=p",
    "--set",
    "clickhouse.database=insight",
    "--set",
    "mariadb.host=m",
    "--set",
    "mariadb.username=insight",
    "--set",
    "mariadb.password=pw",
    "--set",
    "mariadb.database=insight",
    "--set",
    "redis.host=redis",
    "--set",
    "redis.password=rp",
    "--set",
    "redpanda.brokers=rp:9092",
    "--set",
    "authenticator.oidc.clientId=c",
    "--set",
    "authenticator.oidc.clientSecret=s",
    "--set",
    "tenants[0].realm=insight",
    "--set",
    "tenants[0].tenantId=3e1d5a65-434c-95b4-8c1b-eb8f53a39bab",
    "--set",
    "tenants[0].host=x",
    "--set",
    "tenants[0].identityProviders[0].alias=entra",
    "--set",
    "tenants[0].identityProviders[0].providerId=oidc",
    "--set",
    "tenants[0].identityProviders[0].sourceType=ms-entra",
    "--set",
    "tenants[0].identityProviders[0].externalIdClaim=idp_sub",
    "--set",
    "tenants[0].identityProviders[0].config.issuer=https://idp",
    *KEYCLOAK_BROKER,
]


def render(chart: Path, *extra: str) -> tuple[int, str, str]:
    """`helm template` a chart; returns (returncode, stdout, stderr)."""
    proc = subprocess.run(
        ["helm", "template", "contract-test", str(chart), *extra],
        capture_output=True,
        text=True,
        timeout=300,
        check=False,
    )
    return proc.returncode, proc.stdout, proc.stderr


@pytest.fixture(scope="session")
def umbrella_deps() -> Path:
    """Vendor the subcharts once per session.

    Session-scoped on purpose: every module that renders the umbrella needs
    this, and each run rewrites `charts/insight/charts/`.
    """
    proc = subprocess.run(
        ["helm", "dependency", "update", str(UMBRELLA)], capture_output=True, text=True, timeout=300, check=False
    )
    assert proc.returncode == 0, proc.stderr
    return UMBRELLA
