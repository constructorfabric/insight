"""Each tenant in `tenants` can override install feature flags (#4394).

`tenants[].settings` reaches analytics as one JSON map, keyed by tenant UUID,
with only the keys the tenant sets. An unknown key in a tenant entry fails the
render.

Run: pytest charts/insight/tests
"""

from __future__ import annotations

import copy
import json
import os
import shutil
import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]
GITOPS_SCRIPT = CHART.parents[1] / "deploy/gitops/scripts/compose-app-secrets.sh"
TWO_TENANTS = CHART.parents[1] / "deploy/compose/keycloak/tests/two-tenants.values.yaml"
CONFIG_SECRET = "insight-analytics-config"
SETTINGS_KEY = "APP__gears__analytics__config__tenant_settings"
TOKEN_KEY = "APP__gears__analytics__config__ai_assist__token_encryption_key"

TENANT_A = "aaaaaaaa-0000-4000-8000-00000000000a"
TENANT_B = "bbbbbbbb-0000-4000-8000-00000000000b"


def tenants_with(settings_a: dict | None, settings_b: dict | None) -> list[dict]:
    tenants = copy.deepcopy(yaml.safe_load(TWO_TENANTS.read_text())["tenants"])
    for tenant, settings in zip(tenants, (settings_a, settings_b), strict=True):
        if settings is not None:
            tenant["settings"] = settings
    return tenants


def helm_template(tenants: list[dict], *overrides: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [
            "helm", "template", "contract-test", str(CHART), "--namespace", "synthetic",
            "-f", str(CHART / "tests/values.yaml"), "-f", str(TWO_TENANTS),
            "--set-json", f"tenants={json.dumps(tenants)}", *overrides,
        ],
        capture_output=True, text=True, timeout=60, check=False,
    )  # fmt: skip


def analytics_config(tenants: list[dict], *overrides: str) -> dict[str, str]:
    result = helm_template(tenants, *overrides)
    assert result.returncode == 0, result.stderr
    documents = [doc for doc in yaml.safe_load_all(result.stdout) if doc]
    secret = next(doc for doc in documents if doc["kind"] == "Secret" and doc["metadata"]["name"] == CONFIG_SECRET)
    return secret["stringData"]


def test_two_tenants_with_different_settings_get_two_entries() -> None:
    config = analytics_config(
        tenants_with(
            {"metricCatalog": {"tenantMetricsEnabled": True}, "aiAssist": {"enabled": True, "adminOnly": False}},
            {"aiAssist": {"enabled": False}},
        ),
        "--set", "analytics.aiAssist.tokenEncryptionKey=example-token-key",
    )  # fmt: skip

    assert json.loads(config[SETTINGS_KEY]) == {
        TENANT_A: {
            "metric_catalog": {"tenant_metrics_enabled": True},
            "ai_assist": {"enabled": True, "admin_only": False},
        },
        TENANT_B: {"ai_assist": {"enabled": False}},
    }


def test_a_tenant_without_settings_keeps_the_install_values() -> None:
    config = analytics_config(tenants_with({"metricCatalog": {"tenantMetricsEnabled": False}}, None))
    assert json.loads(config[SETTINGS_KEY]) == {TENANT_A: {"metric_catalog": {"tenant_metrics_enabled": False}}}

    config = analytics_config(tenants_with(None, None))
    assert SETTINGS_KEY not in config, "no tenant sets a key, so analytics gets no map"


def test_frontend_settings_do_not_reach_analytics() -> None:
    config = analytics_config(tenants_with({"frontend": {"nav": {"hide": ["zone:reports"]}}}, None))
    assert SETTINGS_KEY not in config, "the authenticator serves the frontend settings, not analytics"


@pytest.mark.parametrize(
    ("case", "tenants"),
    [
        ("unknown settings group", tenants_with({"branding": {"title": "x"}}, None)),
        ("unknown AI key", tenants_with(None, {"aiAssist": {"model": "example-model"}})),
        ("not a boolean", tenants_with({"aiAssist": {"enabled": "yes"}}, None)),
        ("unknown tenant key", [{**tenants_with(None, None)[0], "featureFlags": {}}, tenants_with(None, None)[1]]),
    ],
)
def test_an_unknown_key_in_a_tenant_entry_fails_the_render(case: str, tenants: list[dict]) -> None:
    result = helm_template(tenants)

    assert result.returncode != 0, f"should fail: {case}"
    assert "values don't meet the specifications of the schema" in result.stderr, result.stderr


def test_a_tenant_that_turns_ai_assist_on_needs_the_encryption_key() -> None:
    tenants = tenants_with(None, {"aiAssist": {"enabled": True}})

    refused = helm_template(tenants)
    assert refused.returncode != 0
    assert "tenants[].settings.aiAssist.enabled" in refused.stderr, refused.stderr

    config = analytics_config(tenants, "--set", "analytics.aiAssist.tokenEncryptionKey=example-token-key")
    assert config[TOKEN_KEY] == "example-token-key"
    assert config["APP__gears__analytics__config__ai_assist__enabled"] == "false", "the install default stays off"


def every_setting(value: bool) -> dict:
    """Each key the schema allows in tenants[].settings, set to `value`."""
    schema = json.loads((CHART / "values.schema.json").read_text())
    groups = schema["definitions"]["tenantSettings"]["properties"]
    return {group: dict.fromkeys(spec["properties"], value) for group, spec in groups.items() if group != "frontend"}


STUB_KUBECTL = """#!/usr/bin/env bash
case "$*" in
  *"get sealedsecret"*) exit 1 ;;
  *"-o jsonpath="*) printf '%s' "$STUB_SECRET_VALUE" ;;
  *" get "*) exit 0 ;;
  *"create -f -"*|*"replace -f -"*) { echo "---"; cat; } >> "$STUB_MANIFESTS" ;;
esac
"""

GITOPS_VALUES = {
    "mariadb": {"host": "mariadb.example", "port": 3306, "username": "insight", "database": "insight"},
    "clickhouse": {"host": "clickhouse.example", "port": 8123, "database": "insight"},
    "redis": {"host": "redis.example", "port": 6379},
    "identityResolution": {"deploy": True},
    "authenticator": {"oidc": {"defaultTenantId": TENANT_A, "sourceType": "example-directory"}},
    "analytics": {"aiAssist": {"credentialsSecret": "insight-ai-assist"}},
}


def gitops_config(tenants: list[dict], tmp_path: Path) -> dict[str, str]:
    """Run compose-app-secrets.sh against a stub kubectl; return the analytics config it composes."""
    (tmp_path / "scripts").mkdir()
    shutil.copy(GITOPS_SCRIPT, tmp_path / "scripts")
    env_dir = tmp_path / "environments/contract"
    env_dir.mkdir(parents=True)
    (env_dir / "values.yaml").write_text(yaml.safe_dump({**GITOPS_VALUES, "tenants": tenants}))
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    (bin_dir / "kubectl").write_text(STUB_KUBECTL)
    (bin_dir / "kubectl").chmod(0o755)
    manifests = tmp_path / "manifests.yaml"

    result = subprocess.run(
        ["bash", str(tmp_path / "scripts/compose-app-secrets.sh")],
        env={
            **os.environ,
            "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
            "ENV": "contract", "NS_APP": "synthetic", "RELEASE": "contract-test",
            "STUB_MANIFESTS": str(manifests),
            # base64 of a base64 key of 32 bytes: every secret read decodes to a usable value.
            "STUB_SECRET_VALUE": "QUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQT0=",
        },
        capture_output=True, text=True, timeout=60, check=False,
    )  # fmt: skip
    assert result.returncode == 0, result.stderr
    secret = next(
        doc for doc in yaml.safe_load_all(manifests.read_text()) if doc and doc["metadata"]["name"] == CONFIG_SECRET
    )
    return secret["stringData"]


@pytest.mark.skipif(shutil.which("yq") is None, reason="compose-app-secrets.sh needs yq")
@pytest.mark.parametrize(
    ("case", "settings_a", "settings_b"),
    [
        ("every key on", every_setting(True), None),
        ("every key off", None, every_setting(False)),
        (
            "two tenants, different keys",
            {"aiAssist": {"enabled": True}},
            {"metricCatalog": {"tenantMetricsEnabled": True}},
        ),
        ("no settings", None, None),
        (
            "frontend settings only",
            {"frontend": {"nav": {"hide": ["zone:reports"]}}},
            {"frontend": {"nav": {"planned": []}}, "aiAssist": {"enabled": True}},
        ),
    ],
)
def test_the_gitops_script_composes_the_same_tenant_settings_as_the_chart(
    case: str, settings_a: dict | None, settings_b: dict | None, tmp_path: Path
) -> None:
    tenants = tenants_with(settings_a, settings_b)
    chart = analytics_config(tenants, "--set", "analytics.aiAssist.tokenEncryptionKey=example-token-key")
    gitops = gitops_config(tenants, tmp_path)

    assert json.loads(gitops.get(SETTINGS_KEY, "{}")) == json.loads(chart.get(SETTINGS_KEY, "{}")), case
