from __future__ import annotations

from pathlib import Path

import yaml
from test_umbrella_alerts_contract import GITOPS, TENANT, config_secret, refused, rendered

PREFIX = "APP__gears__insight_v3_core__config__"
CREDENTIAL = (f"{PREFIX}service_token_endpoint", f"{PREFIX}service_private_key_path")
KEY_SECRET = {"insightV3Core.serviceKey.secret": "insight-v3-service-key"}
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
