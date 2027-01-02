from __future__ import annotations

import copy
import json
import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]
TESTS = CHART.parents[1] / "deploy/compose/keycloak/tests"
TWO_TENANTS = TESTS / "two-tenants.values.yaml"
LOCAL_LOGIN = TESTS / "local-login.values.yaml"
SECRET = "insight-authenticator-config"
KEY = "APP__gears__authenticator__config__idp__"

TENANT_A = "aaaaaaaa-0000-4000-8000-00000000000a"
TENANT_B = "bbbbbbbb-0000-4000-8000-00000000000b"
TENANT_LOCAL = "eeeeeeee-0000-4000-8000-00000000000e"


def tenants_of(values: Path) -> list[dict]:
    return copy.deepcopy(yaml.safe_load(values.read_text())["tenants"])


def helm_template(*overrides: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [
            "helm", "template", "contract-test", str(CHART), "--namespace", "synthetic",
            "-f", str(CHART / "tests/values.yaml"), *overrides,
        ],
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )  # fmt: skip


def authenticator_config(*overrides: str) -> dict[str, str]:
    result = helm_template(*overrides)
    assert result.returncode == 0, result.stderr
    documents = [doc for doc in yaml.safe_load_all(result.stdout) if doc]
    secret = next(doc for doc in documents if doc["kind"] == "Secret" and doc["metadata"]["name"] == SECRET)
    return secret["stringData"]


def test_each_tenant_identity_provider_reaches_the_gear_under_its_own_tenant() -> None:
    config = authenticator_config("-f", str(TWO_TENANTS))

    assert json.loads(config[KEY + "brokered_idps"]) == {
        TENANT_A: {"upstream": {"source_type": "corp-directory", "external_id_claim": "idp_sub"}},
        TENANT_B: {
            "upstream": {"source_type": "corp-directory", "external_id_claim": "idp_sub"},
            "partner": {"source_type": "partner-directory", "external_id_claim": "idp_sub"},
            "outsider": {"source_type": "outsider-directory", "external_id_claim": "idp_sub"},
            "github": {"source_type": "github", "external_id_claim": "idp_sub"},
        },
    }
    assert json.loads(config[KEY + "local_login"]) == {}
    assert KEY + "source_type" not in config
    assert KEY + "external_id_claim" not in config


def test_a_local_login_reaches_the_gear_under_its_own_tenant_only() -> None:
    tenants = tenants_of(TWO_TENANTS) + tenants_of(LOCAL_LOGIN)
    config = authenticator_config(
        "-f", str(TWO_TENANTS), "-f", str(LOCAL_LOGIN), "--set-json", f"tenants={json.dumps(tenants)}"
    )

    assert json.loads(config[KEY + "local_login"]) == {
        TENANT_LOCAL: {"source_type": "keycloak", "external_id_claim": "idp_sub"}
    }
    assert set(json.loads(config[KEY + "brokered_idps"])) == {TENANT_A, TENANT_B}


def test_an_email_install_names_no_source_type() -> None:
    tenants = tenants_of(TWO_TENANTS)
    for tenant in tenants:
        tenant.pop("admins", None)
        for idp in tenant["identityProviders"]:
            del idp["sourceType"], idp["externalIdClaim"]
    config = authenticator_config(
        "-f", str(TWO_TENANTS),
        "--set-json", f"tenants={json.dumps(tenants)}",
        "--set", "authenticator.oidc.resolveBy=email",
        "--set", "identityResolution.rosterSourceType=bamboohr",
    )  # fmt: skip

    assert json.loads(config[KEY + "brokered_idps"]) == {}
    assert json.loads(config[KEY + "local_login"]) == {}


def _without(field: str, tenant: int, idp: int) -> list[dict]:
    tenants = tenants_of(TWO_TENANTS)
    del tenants[tenant]["identityProviders"][idp][field]
    return tenants


def _local_without(field: str) -> list[dict]:
    tenants = tenants_of(LOCAL_LOGIN)
    del tenants[0]["localLogin"][field]
    return tenants


@pytest.mark.parametrize(
    ("case", "overrides", "message"),
    [
        (
            "a provider without a claim",
            ["--set-json", f"tenants={json.dumps(_without('externalIdClaim', 1, 1))}"],
            "tenants[1].identityProviders[1] (alias partner) needs sourceType and externalIdClaim",
        ),
        (
            "a provider of another tenant without a source type",
            ["--set-json", f"tenants={json.dumps(_without('sourceType', 0, 0))}"],
            "tenants[0].identityProviders[0] (alias upstream) needs sourceType and externalIdClaim",
        ),
        (
            "a local login without a source type",
            ["-f", str(LOCAL_LOGIN), "--set-json", f"tenants={json.dumps(_local_without('sourceType'))}"],
            "tenants[0].localLogin needs sourceType and externalIdClaim",
        ),
        (
            "email mode with provider source types",
            [
                "-f",
                str(TWO_TENANTS),
                "--set",
                "authenticator.oidc.resolveBy=email",
                "--set",
                "identityResolution.rosterSourceType=bamboohr",
            ],
            "an email login reads no source type",
        ),
    ],
)
def test_the_chart_refuses_an_ambiguous_login_source(case: str, overrides: list[str], message: str) -> None:
    result = helm_template(*overrides)

    assert result.returncode != 0, f"should refuse: {case}"
    assert message in result.stderr, f"wrong refusal for {case}: {result.stderr}"


@pytest.mark.parametrize(
    ("path", "value", "replacement"),
    [
        ("authenticator.oidc.sourceType", '"ms-entra"', "set sourceType on each identity provider in `tenants`"),
        ("authenticator.oidc.externalIdClaim", '"oid"', "set externalIdClaim on each identity provider"),
        ("authenticator.oidc.issuerUrl", '"https://app.example.test/kc/realms/x"', "the issuer of a tenant is"),
        ("authenticator.oidc.redirectUri", '"https://app.example.test/auth/callback"', "the callback of a tenant is"),
        ("keycloakConfig.filesLocations", '"/config/*.json"', "move the realm to a `tenants` entry"),
        ("keycloakConfig.realmsConfigMap", '"realms"', "move the realm to a `tenants` entry"),
    ],
)
def test_the_chart_refuses_a_removed_value_and_names_the_replacement(path: str, value: str, replacement: str) -> None:
    result = helm_template("--set-json", f"{path}={value}")

    assert result.returncode != 0, f"should refuse: {path}"
    assert f"{path} is removed: " in result.stderr, result.stderr
    assert replacement in result.stderr, result.stderr


@pytest.mark.parametrize(
    "path", ["authenticator.oidc.issuerUrl", "keycloakConfig.filesLocations", "keycloakConfig.realmsConfigMap"]
)
def test_an_empty_removed_value_renders(path: str) -> None:
    result = helm_template("--set", f"{path}=")

    assert result.returncode == 0, f"{path}: {result.stderr}"


def test_the_chart_refuses_an_install_without_tenants() -> None:
    result = helm_template("--set-json", "tenants=[]")

    assert result.returncode != 0
    assert "tenants is required" in result.stderr, result.stderr
