"""Umbrella render-contract for the alerts and scoring settings of insight-v3-core in the analytics pod.

The facts here are invisible in a diff of either chart alone. The destinations
an operator lists in values become environment keys, and the service lowercases
every environment key before it reads it, so a name with an uppercase letter is
served under a spelling nobody configured; the render has to refuse it. Under
`credentials.autoGenerate: false` the whole config Secret is composed outside
the chart, so a destinations map in values renders nothing and exits 0 — the
service then starts with alerts on and nowhere to notify. Both guards live
outside the credential-mode body on purpose, and a test inside that body would
fall silent in exactly the mode that most needs it.

Renders the umbrella from a synthetic values set, never from a gitops overlay:
an overlay is free to change what it enables, and a contract test that follows
it stops asserting silently instead of failing.
"""

from __future__ import annotations

import subprocess
from pathlib import Path

import pytest
import yaml

HERE = Path(__file__).resolve()
REPO_ROOT = HERE.parents[3]
UMBRELLA = REPO_ROOT / "charts" / "insight"

TENANT = "3e1d5a65-434c-95b4-8c1b-eb8f53a39bab"
WEBHOOK = "https://discord.example.test/api/webhooks/1/x"

BASE = {
    "global.insightV3Core.deploy": "true",
    "authenticator.oidc.defaultTenantId": TENANT,
    "identityResolution.deploy": "true",
    "clickhouse.host": "ch",
    "clickhouse.username": "u",
    "clickhouse.database": "insight",
    "mariadb.host": "m",
    "mariadb.username": "insight",
    "mariadb.database": "insight",
    "redis.host": "redis",
    "redpanda.brokers": "rp:9092",
    "authenticator.oidc.clientId": "c",
    "authenticator.oidc.clientSecret": "s",
    "tenants[0].realm": "insight" if "tenants[0].realm" != "tenants[0].tenantId" else TENANT,
    "tenants[0].tenantId": "3e1d5a65-434c-95b4-8c1b-eb8f53a39bab"
    if "tenants[0].tenantId" != "tenants[0].tenantId"
    else TENANT,
    "tenants[0].host": "x" if "tenants[0].host" != "tenants[0].tenantId" else TENANT,
    "tenants[0].identityProviders[0].alias": "entra"
    if "tenants[0].identityProviders[0].alias" != "tenants[0].tenantId"
    else TENANT,
    "tenants[0].identityProviders[0].providerId": "oidc"
    if "tenants[0].identityProviders[0].providerId" != "tenants[0].tenantId"
    else TENANT,
    "tenants[0].identityProviders[0].sourceType": "ms-entra"
    if "tenants[0].identityProviders[0].sourceType" != "tenants[0].tenantId"
    else TENANT,
    "tenants[0].identityProviders[0].externalIdClaim": "idp_sub"
    if "tenants[0].identityProviders[0].externalIdClaim" != "tenants[0].tenantId"
    else TENANT,
    "tenants[0].identityProviders[0].config.issuer": "https://idp"
    if "tenants[0].identityProviders[0].config.issuer" != "tenants[0].tenantId"
    else TENANT,
    "keycloak.deploy": "true",
    "keycloak.admin.existingSecret": "kc-admin",
    "keycloak.database.host": "m",
    "keycloak.database.username": "keycloak",
    "keycloak.database.passwordSecret.name": "kc-db",
    "keycloak.database.passwordSecret.key": "password",
    "keycloak.hostname": "https://x/kc",
    "keycloakConfig.enabled": "true",
    "keycloakConfig.url": "https://x/kc",
}
ALERTS_ON = {"analytics.v3.alerts.enabled": "true", "analytics.v3.alerts.redis.host": "redis"}
GITOPS = {"credentials.autoGenerate": "false", "credentials.deploymentMode": "gitops"}

DESTINATIONS_PREFIX = "APP__gears__insight_v3_core__config__alerts__destinations__"


def destination(name: str) -> dict[str, str]:
    return {
        f"analytics.v3.alerts.destinations.{name}.provider": "discord",
        f"analytics.v3.alerts.destinations.{name}.webhook_url": WEBHOOK,
    }


@pytest.fixture(scope="session")
def umbrella() -> Path:
    """Vendor the subcharts once per session; every render here needs them."""
    done = subprocess.run(
        ["helm", "dependency", "update", str(UMBRELLA)], capture_output=True, text=True, timeout=300, check=False
    )
    assert done.returncode == 0, done.stderr
    return UMBRELLA


def render(umbrella: Path, overrides: dict[str, str]) -> subprocess.CompletedProcess[str]:
    args = ["helm", "template", "contract-test", str(umbrella)]
    for key, value in {**BASE, **overrides}.items():
        args += ["--set", f"{key}={value}"]
    return subprocess.run(args, capture_output=True, text=True, timeout=300, check=False)


def rendered(umbrella: Path, **overrides: str) -> list[dict]:
    done = render(umbrella, overrides)
    assert done.returncode == 0, done.stderr
    return [doc for doc in yaml.safe_load_all(done.stdout) if doc]


def refused(umbrella: Path, **overrides: str) -> str:
    """The stderr of a render that must be refused."""
    done = render(umbrella, overrides)
    assert done.returncode != 0, f"render should have failed, got:\n{done.stdout}"
    return done.stderr


def config_secret(docs: list[dict]) -> dict[str, str]:
    (secret,) = [
        doc for doc in docs if doc.get("kind") == "Secret" and doc["metadata"]["name"] == "insight-v3-core-config"
    ]
    return secret["stringData"]


def test_a_lowercase_destination_renders_into_the_config_secret(umbrella: Path) -> None:
    data = config_secret(rendered(umbrella, **ALERTS_ON, **destination("ops-team")))

    assert data[f"{DESTINATIONS_PREFIX}ops-team__provider"] == "discord"
    assert data[f"{DESTINATIONS_PREFIX}ops-team__webhook_url"] == WEBHOOK


def test_a_destination_with_an_uppercase_letter_refuses_to_render(umbrella: Path) -> None:
    stderr = refused(umbrella, **ALERTS_ON, **destination("Ops-Team"))

    assert "analytics.v3.alerts.destinations.Ops-Team must be a lowercase name" in stderr


def test_a_destination_named_outside_the_service_charset_refuses_to_render(umbrella: Path) -> None:
    stderr = refused(umbrella, **ALERTS_ON, **destination("ops team"))

    assert "analytics.v3.alerts.destinations.ops team must be a lowercase name" in stderr


def test_destinations_in_values_under_gitops_refuse_to_render_without_a_sealed_secret(umbrella: Path) -> None:
    stderr = refused(umbrella, **ALERTS_ON, **GITOPS, **destination("ops"))

    assert "credentials.autoGenerate is false" in stderr


def test_a_sealed_secret_carries_the_destinations_under_gitops(umbrella: Path) -> None:
    docs = rendered(umbrella, **ALERTS_ON, **GITOPS, **{"analytics.v3.alerts.existingSecret": "sealed-alerts"})

    (deployment,) = [
        doc for doc in docs if doc.get("kind") == "Deployment" and doc["metadata"]["name"].endswith("-analytics")
    ]
    sources = deployment["spec"]["template"]["spec"]["containers"][0]["envFrom"]
    assert {"secretRef": {"name": "sealed-alerts"}} in sources


def test_alerts_off_renders_no_alerts_leaf_anywhere(umbrella: Path) -> None:
    text = yaml.safe_dump_all(rendered(umbrella))

    assert "__alerts__" not in text


PREFIX = "APP__gears__insight_v3_core__config__"
CREDENTIAL = (f"{PREFIX}service_token_endpoint", f"{PREFIX}service_private_key_path")
KEY_SECRET = {"analytics.v3.serviceKey.secret": "insight-v3-service-key"}
PRINCIPAL = "authenticator.serviceTokens.services.insight-v3"
REGISTERED = {f"{PRINCIPAL}.public_keys[0]": "pem", f"{PRINCIPAL}.tenants[0]": TENANT}
SERVICE_KEY = {**KEY_SECRET, **REGISTERED}


def test_the_nightly_job_gets_the_platform_redis_with_alerts_off(umbrella: Path) -> None:
    docs = rendered(umbrella)
    data = config_secret(docs)
    (authenticator,) = [
        doc for doc in docs if doc.get("kind") == "Secret" and doc["metadata"]["name"] == "insight-authenticator-config"
    ]

    platform_redis = authenticator["stringData"]["APP__gears__authenticator__config__redis_url"]
    password = data[f"{PREFIX}scoring_nightly__redis_password"]
    assert data[f"{PREFIX}scoring_nightly__redis_url"] == "redis://redis:6379"
    assert platform_redis == f"redis://:{password}@redis:6379"
    assert f"{PREFIX}alerts__enabled" not in data


def test_a_named_service_key_renders_the_scoring_credential(umbrella: Path) -> None:
    data = config_secret(rendered(umbrella, **SERVICE_KEY))

    assert data[f"{PREFIX}service_token_endpoint"] == (
        "http://contract-test-authenticator.default.svc.cluster.local:8093/internal/token"
    )
    assert data[f"{PREFIX}service_private_key_path"] == "/keys/insight-v3.key.pem"
    assert data[f"{PREFIX}tenant_id"] == TENANT


def test_without_a_service_key_no_scoring_credential_renders(umbrella: Path) -> None:
    data = config_secret(rendered(umbrella))

    assert [key for key in CREDENTIAL if key in data] == []


def secret(docs: list[dict], name: str) -> dict[str, str]:
    (found,) = [doc for doc in docs if doc.get("kind") == "Secret" and doc["metadata"]["name"] == name]
    return found["stringData"]


def test_the_service_and_its_migration_get_the_install_tenant_with_or_without_a_service_key(umbrella: Path) -> None:
    for values in ({}, SERVICE_KEY):
        docs = rendered(umbrella, **values)

        for name in ("insight-v3-core-config", "insight-v3-core-migrate-env"):
            assert secret(docs, name).get(f"{PREFIX}tenant_id") == TENANT, f"should hold the tenant: {name} {values}"


def test_a_service_key_without_a_registered_principal_refuses_to_render(umbrella: Path) -> None:
    for mode in ({}, GITOPS):
        stderr = refused(umbrella, **KEY_SECRET, **mode)

        assert "authenticator.serviceTokens.services.insight-v3" in stderr


def test_a_principal_registered_for_another_tenant_refuses_to_render(umbrella: Path) -> None:
    other = {f"{PRINCIPAL}.public_keys[0]": "pem", f"{PRINCIPAL}.tenants[0]": "00000000-0000-4000-8000-000000000000"}

    assert TENANT in refused(umbrella, **KEY_SECRET, **other)


def authenticator_registry(docs: list[dict]) -> dict:
    (config,) = [
        doc
        for doc in docs
        if doc.get("kind") == "ConfigMap" and doc["metadata"]["name"].endswith("authenticator-gears-config")
    ]
    host = yaml.safe_load(config["data"]["authenticator.yaml"])
    return host["gears"]["authenticator"]["config"]["service_tokens"]["services"]


def test_a_principal_without_tenants_gets_the_install_tenant(umbrella: Path) -> None:
    docs = rendered(umbrella, **KEY_SECRET, **{f"{PRINCIPAL}.public_keys[0]": "pem"})

    assert authenticator_registry(docs)["insight-v3"]["tenants"] == [TENANT]


def test_a_principal_keeps_the_tenants_it_names(umbrella: Path) -> None:
    docs = rendered(umbrella, **SERVICE_KEY)

    assert authenticator_registry(docs)["insight-v3"]["tenants"] == [TENANT]
