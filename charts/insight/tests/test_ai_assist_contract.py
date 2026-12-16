"""The analytics pod takes each AI assist key from one source only.

With `analytics.aiAssist.credentialsSecret` empty, the keys come from values
through `insight-analytics-config`. With it set, the pod reads them from that
Secret by `secretKeyRef`, and no config Secret carries a copy.

Run: pytest charts/insight/tests
"""

from __future__ import annotations

import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]

KEYCLOAK = [
    "--set", "keycloakConfig.enabled=true",
    "--set", "keycloakConfig.url=https://kc.example.test",
    "--set", "authenticator.oidc.defaultTenantId=0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f",
]  # fmt: skip

TOKEN_KEY = "APP__gears__analytics__config__ai_assist__token_encryption_key"
API_KEY = "APP__gears__analytics__config__ai_assist__api_key"
CONFIG_SECRET = "insight-analytics-config"
CREDENTIALS_SECRET = "insight-ai-assist"

FROM_VALUES = [
    "--set", "analytics.aiAssist.enabled=true",
    "--set", "analytics.aiAssist.tokenEncryptionKey=example-token-key",
    "--set", "analytics.aiAssist.apiKey=example-api-key",
]  # fmt: skip
FROM_SECRET = [
    "--set", "analytics.aiAssist.enabled=true",
    "--set", f"analytics.aiAssist.credentialsSecret={CREDENTIALS_SECRET}",
]  # fmt: skip
GITOPS = ["--set", "credentials.autoGenerate=false", "--set", "credentials.deploymentMode=gitops"]

#: Case -> (helm overrides, the source of each key: `config` or `secretKeyRef`).
CASES = {
    "credentialsSecret empty": (FROM_VALUES, {TOKEN_KEY: {"config"}, API_KEY: {"config"}}),
    "credentialsSecret set": (FROM_SECRET, {TOKEN_KEY: {"secretKeyRef"}, API_KEY: {"secretKeyRef"}}),
    "credentialsSecret set, gitops": (FROM_SECRET + GITOPS, {TOKEN_KEY: {"secretKeyRef"}, API_KEY: {"secretKeyRef"}}),
}


@pytest.fixture(scope="session")
def chart_dependencies() -> None:
    result = subprocess.run(
        ["helm", "dependency", "update", str(CHART)], capture_output=True, text=True, timeout=300, check=False
    )
    assert result.returncode == 0, result.stderr


def _render(overrides: list[str]) -> list[dict]:
    result = subprocess.run(
        [
            "helm", "template", "contract-test", str(CHART),
            "--values", str(CHART / "tests" / "values.yaml"),
            *KEYCLOAK, *overrides,
        ],
        capture_output=True, text=True, timeout=300, check=False,
    )  # fmt: skip
    assert result.returncode == 0, result.stderr
    return [document for document in yaml.safe_load_all(result.stdout) if document]


def _analytics_env(documents: list[dict]) -> list[dict]:
    deployment = next(
        d for d in documents if d["kind"] == "Deployment" and d["metadata"]["name"] == "contract-test-analytics"
    )
    return deployment["spec"]["template"]["spec"]["containers"][0].get("env", [])


def _sources(documents: list[dict]) -> dict[str, set[str]]:
    found: dict[str, set[str]] = {}
    for document in documents:
        if document["kind"] == "Secret" and document["metadata"]["name"] == CONFIG_SECRET:
            for key in (TOKEN_KEY, API_KEY):
                if key in document.get("stringData", {}):
                    found.setdefault(key, set()).add("config")

    for entry in _analytics_env(documents):
        if entry["name"] in (TOKEN_KEY, API_KEY):
            ref = entry["valueFrom"]["secretKeyRef"]
            assert ref["name"] == CREDENTIALS_SECRET, entry
            found.setdefault(entry["name"], set()).add("secretKeyRef")
    return found


@pytest.mark.parametrize(("overrides", "expected"), CASES.values(), ids=CASES.keys())
def test_each_ai_assist_key_has_one_source(
    chart_dependencies: None, overrides: list[str], expected: dict[str, set[str]]
) -> None:
    assert _sources(_render(overrides)) == expected


def test_ai_assist_off_without_a_secret_gives_the_pod_no_keys(chart_dependencies: None) -> None:
    assert _sources(_render([])) == {}, "a disabled AI assist must not read its keys"


def test_ai_assist_off_at_install_reads_a_named_secret_as_optional(chart_dependencies: None) -> None:
    documents = _render(["--set", f"analytics.aiAssist.credentialsSecret={CREDENTIALS_SECRET}"])
    refs = {e["name"]: e["valueFrom"]["secretKeyRef"] for e in _analytics_env(documents) if "valueFrom" in e}

    assert refs[TOKEN_KEY] == {"name": CREDENTIALS_SECRET, "key": "token-encryption-key", "optional": True}, (
        "a tenant can turn AI assist on, so the pod reads the key, and a missing Secret must not stop the pod"
    )
    assert refs[API_KEY] == {"name": CREDENTIALS_SECRET, "key": "api-key", "optional": True}


def test_the_stand_key_is_optional_and_the_encryption_key_is_not(chart_dependencies: None) -> None:
    refs = {e["name"]: e["valueFrom"]["secretKeyRef"] for e in _analytics_env(_render(FROM_SECRET)) if "valueFrom" in e}

    assert refs[TOKEN_KEY] == {"name": CREDENTIALS_SECRET, "key": "token-encryption-key"}
    assert refs[API_KEY] == {"name": CREDENTIALS_SECRET, "key": "api-key", "optional": True}


def _pod_template(overrides: list[str]) -> dict:
    deployment = next(
        d
        for d in _render(overrides)
        if d["kind"] == "Deployment" and d["metadata"]["name"] == "contract-test-analytics"
    )
    return deployment["spec"]["template"]


@pytest.mark.parametrize(
    "change",
    [
        "analytics.aiAssist.enabled=false",
        "analytics.aiAssist.adminOnly=false",
        "analytics.aiAssist.model=example-model",
        "analytics.aiAssist.credentialsSecret=example-secret",
    ],
)
def test_an_ai_assist_setting_change_rolls_the_analytics_pods(chart_dependencies: None, change: str) -> None:
    before = _pod_template(FROM_SECRET)
    after = _pod_template([*FROM_SECRET, "--set", change])

    assert before != after, f"should change the pod template: {change}"
