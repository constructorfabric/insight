from __future__ import annotations

import subprocess
from pathlib import Path
from urllib.parse import urlsplit

import yaml

CHART = Path(__file__).resolve().parents[1]


def render(*overrides: str) -> list[dict]:
    result = subprocess.run(
        [
            "helm",
            "template",
            "contract-test",
            str(CHART),
            "--namespace",
            "synthetic",
            "-f",
            str(CHART / "tests/values.yaml"),
            *(arg for override in overrides for arg in ("--set", override)),
        ],
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    return [doc for doc in yaml.safe_load_all(result.stdout) if doc]


def resource(documents: list[dict], kind: str, name: str) -> dict:
    return next(doc for doc in documents if doc["kind"] == kind and doc["metadata"]["name"] == name)


def test_authenticator_trusts_the_issuer_the_umbrella_mints() -> None:
    documents = render()
    secret = resource(documents, "Secret", "insight-authenticator-config")
    gateway_issuer = secret["stringData"]["APP__gears__authenticator__config__gateway_issuer"]
    config_map = resource(documents, "ConfigMap", "contract-test-authenticator-gears-config")
    plugin = yaml.safe_load(config_map["data"]["authenticator.yaml"])["gears"]["oidc-authn-plugin"]["config"]
    certificate = resource(documents, "Certificate", "contract-test-authenticator-authn-tls")

    assert plugin["jwt"]["trusted_issuers"] == [{"issuer": gateway_issuer}]
    assert plugin["s2s_oauth"]["discovery_url"] == gateway_issuer
    assert urlsplit(gateway_issuer).hostname in certificate["spec"]["dnsNames"]


def test_the_standalone_v3_core_trusts_the_issuer_the_umbrella_mints() -> None:
    documents = render("global.insightV3Core.deploy=true")
    secret = resource(documents, "Secret", "insight-authenticator-config")
    gateway_issuer = secret["stringData"]["APP__gears__authenticator__config__gateway_issuer"]
    config_map = resource(documents, "ConfigMap", "contract-test-v3-core-gears-config")
    plugin = yaml.safe_load(config_map["data"]["insight.yaml"])["gears"]["oidc-authn-plugin"]["config"]
    deployment = resource(documents, "Deployment", "contract-test-v3-core")
    pod = deployment["spec"]["template"]["spec"]
    mounts = {mount["name"]: mount["mountPath"] for mount in pod["containers"][0]["volumeMounts"]}
    volumes = {volume["name"]: volume for volume in pod["volumes"]}

    assert plugin["jwt"]["trusted_issuers"] == [{"issuer": gateway_issuer}]
    assert plugin["s2s_oauth"]["discovery_url"] == gateway_issuer
    assert plugin["http_client"]["custom_ca_certificate_paths"] == ["/etc/insight/authn-ca/ca.crt"]
    assert mounts["authn-ca"] == "/etc/insight/authn-ca"
    assert volumes["authn-ca"]["secret"]["secretName"] == "insight-authenticator-authn-tls-cert"
