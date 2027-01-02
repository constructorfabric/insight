"""One host per tenant in the authenticator and the routes (#4456).

The authenticator signs in on the host of a tenant against the realm of that
tenant, and refuses a token of another tenant. The chart derives the host map
from the tenants value, so it must agree with the rendered realms.

Run: pytest charts/insight/tests
"""

from __future__ import annotations

import json
import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]
TWO_TENANTS = CHART.parents[1] / "deploy/compose/keycloak/tests/two-tenants.values.yaml"
SECRETS = "templates/secrets.yaml"
PLATFORM_CONFIG = "templates/platform-config.yaml"
HOSTS_CONFIG_MAP = "templates/authenticator-hosts.yaml"
AUTHENTICATOR_DEPLOYMENT = "templates/authenticator.yaml"
CONNECTORS = "templates/connectors.yaml"
RECONCILE = "templates/ingestion/reconcile-cron.yaml"
REALMS = "templates/keycloak-tenant-realms.yaml"
GATEWAY_ROUTE = "charts/gateway/templates/httproute.yaml"
KEYCLOAK_ROUTE = "charts/keycloak/templates/httproute.yaml"
ENV = "APP__gears__authenticator__config__"


@pytest.fixture(scope="session", autouse=True)
def chart_dependencies() -> None:
    result = subprocess.run(
        ["helm", "dependency", "update", str(CHART)], capture_output=True, text=True, timeout=300, check=False
    )
    assert result.returncode == 0, result.stderr


def _helm(template: str, *overrides: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [
            "helm", "template", "contract-test", str(CHART),
            "--values", str(CHART / "tests" / "values.yaml"),
            *overrides,
            "--show-only", template,
        ],
        capture_output=True, text=True, timeout=300, check=False,
    )  # fmt: skip


def _render_all(template: str, *overrides: str) -> list[dict]:
    result = _helm(template, *overrides)
    assert result.returncode == 0, result.stderr
    return [doc for doc in yaml.safe_load_all(result.stdout) if doc]


def _authenticator_env(*overrides: str) -> dict[str, str]:
    docs = _render_all(SECRETS, *overrides)
    secret = next(doc for doc in docs if doc["metadata"]["name"] == "insight-authenticator-config")
    return secret["stringData"]


def _hosts_env(*overrides: str) -> dict[str, str]:
    (config_map,) = _render_all(HOSTS_CONFIG_MAP, *overrides)
    return config_map.get("data") or {}


def _hosts(*overrides: str) -> dict[str, dict]:
    return json.loads(_hosts_env("--values", str(TWO_TENANTS), *overrides)[f"{ENV}idp__hosts"])


def _realms() -> list[dict]:
    (config_map,) = _render_all(REALMS, "--values", str(TWO_TENANTS))
    return [yaml.safe_load(body) for body in config_map["data"].values()]


def test_each_tenant_host_signs_in_against_its_own_realm() -> None:
    hosts = _hosts()
    realms = _realms()

    assert len(hosts) == len(realms) == 2
    for realm in realms:
        frontend = realm["attributes"]["frontendUrl"]
        host = frontend.removeprefix("https://").split("/", 1)[0]
        (client,) = realm["clients"]
        entry = hosts[host]
        assert entry["issuer_url"] == f"{frontend}/realms/{realm['realm']}", host
        assert entry["client_id"] == client["clientId"], host
        assert [entry["redirect_uri"]] == client["redirectUris"], host
        assert entry["tenant_id"] == realm["attributes"]["insightTenantId"], host


def test_no_two_hosts_share_a_tenant_or_an_issuer() -> None:
    hosts = _hosts().values()

    assert len({entry["tenant_id"] for entry in hosts}) == len(hosts)
    assert len({entry["issuer_url"] for entry in hosts}) == len(hosts)


def test_a_tenant_with_its_own_client_secret_names_its_env_var_and_holds_no_secret() -> None:
    hosts = _hosts()

    assert hosts["tenant-b.insight.example"]["client_secret_env"] == "TENANT_B_AUTHENTICATOR_CLIENT_SECRET"
    assert "client_secret_env" not in hosts["tenant-a.insight.example"], "tenant A uses authenticator.oidc.clientSecret"
    assert all("client_secret" not in entry for entry in hosts.values())


@pytest.mark.parametrize(
    "extra_env",
    [
        [],
        ["--set", "authenticator.extraEnv[0].name=TENANT_B_AUTHENTICATOR_CLIENT_SECRET"],
        ["--set", "authenticator.extraEnv[0].name=TENANT_B_AUTHENTICATOR_CLIENT_SECRET",
         "--set", "authenticator.extraEnv[0].value=plain"],
    ],
)  # fmt: skip
def test_a_tenant_client_secret_env_must_come_from_a_secret(extra_env: list[str]) -> None:
    result = _helm(
        HOSTS_CONFIG_MAP, "--values", str(TWO_TENANTS), "--set-json", "authenticator.extraEnv=[]", *extra_env
    )

    assert result.returncode != 0, f"should refuse: {extra_env}"
    assert "add it to authenticator.extraEnv with valueFrom.secretKeyRef" in result.stderr


def test_the_authenticator_reads_the_host_map_and_the_tenant_client_secret() -> None:
    (deployment,) = _render_all(AUTHENTICATOR_DEPLOYMENT, "--values", str(TWO_TENANTS))
    containers = deployment["spec"]["template"]["spec"]["containers"]
    container = next(c for c in containers if c["name"] == "authenticator")

    assert {"configMapRef": {"name": "insight-authenticator-hosts"}} in container["envFrom"]
    env = {entry["name"]: entry for entry in container["env"]}
    assert env["TENANT_B_AUTHENTICATOR_CLIENT_SECRET"]["valueFrom"]["secretKeyRef"] == {
        "name": "insight-keycloak-config",
        "key": "TENANT_B_AUTHENTICATOR_CLIENT_SECRET",
    }


def test_the_host_map_is_not_in_the_authenticator_secret() -> None:
    env = _authenticator_env("--values", str(TWO_TENANTS))

    assert f"{ENV}idp__hosts" not in env
    assert f"{ENV}csrf_origins" not in env


def test_csrf_origins_are_the_exact_tenant_origins() -> None:
    env = _hosts_env("--values", str(TWO_TENANTS), "--set", "authenticator.csrfOrigins[0]=https://app.example.test")

    assert env[f"{ENV}csrf_origins"].split() == [
        "https://app.example.test",
        "https://tenant-a.insight.example",
        "https://tenant-b.insight.example",
    ]


def test_the_authenticator_gets_no_single_issuer_beside_the_tenants() -> None:
    env = _authenticator_env("--values", str(TWO_TENANTS))

    assert f"{ENV}idp__issuer_url" not in env
    assert f"{ENV}redirect_uri" not in env


def test_the_tenant_urls_take_the_scheme_of_the_keycloak_hostname() -> None:
    http = ["--set", "keycloak.hostname=http://app.example.test/kc"]
    hosts = _hosts(*http)
    origins = _hosts_env("--values", str(TWO_TENANTS), *http)[f"{ENV}csrf_origins"].split()

    assert hosts["tenant-a.insight.example"]["issuer_url"] == "http://tenant-a.insight.example/kc/realms/tenant-a"
    assert hosts["tenant-a.insight.example"]["redirect_uri"] == "http://tenant-a.insight.example/auth/callback"
    assert origins == ["http://tenant-a.insight.example", "http://tenant-b.insight.example"]


@pytest.mark.parametrize(
    ("route_hosts", "served"),
    [
        (["*.insight.example"], True),
        (["tenant-a.insight.example", "tenant-b.insight.example"], True),
        (["tenant-a.insight.example"], False),
        (["*.other.example"], False),
        (["*.tenant-a.insight.example"], False),
    ],
)
def test_every_tenant_host_must_be_a_route_hostname(route_hosts: list[str], served: bool) -> None:
    sets = [f"gateway.route.hosts[{i}]={host}" for i, host in enumerate(route_hosts)]
    args = ["--values", str(TWO_TENANTS)]
    for item in sets:
        args += ["--set", item]

    result = _helm(SECRETS, *args)

    assert (result.returncode == 0) is served, f"route hosts {route_hosts}: {result.stderr}"
    if not served:
        assert "is not a hostname of gateway.route" in result.stderr


@pytest.mark.parametrize(("template", "prefix"), [(GATEWAY_ROUTE, "gateway"), (KEYCLOAK_ROUTE, "keycloak")])
def test_a_route_serves_the_wildcard_tenant_host(template: str, prefix: str) -> None:
    (route,) = _render_all(
        template,
        "--set", f"{prefix}.route.enabled=true",
        "--set", f"{prefix}.route.host=app.example.test",
        "--set", f"{prefix}.route.hosts[0]=*.insight.example",
    )  # fmt: skip

    assert route["spec"]["hostnames"] == ["app.example.test", "*.insight.example"]


SUSPEND_A = ("--set", "tenants[0].suspended=true")
TENANT_A = "aaaaaaaa-0000-4000-8000-00000000000a"


def _realms_with(*overrides: str) -> dict[str, dict]:
    (config_map,) = _render_all(REALMS, "--values", str(TWO_TENANTS), *overrides)
    return {name.removesuffix(".yaml"): yaml.safe_load(body) for name, body in config_map["data"].items()}


def _hosts_checksum(*overrides: str) -> str:
    (deployment,) = _render_all(AUTHENTICATOR_DEPLOYMENT, "--values", str(TWO_TENANTS), *overrides)
    return deployment["spec"]["template"]["metadata"]["annotations"]["checksum/hosts"]


def _connectors_suspended(*overrides: str) -> list[str]:
    docs = _render_all(CONNECTORS, "--values", str(TWO_TENANTS), *overrides)
    (config_map,) = (doc for doc in docs if doc["kind"] == "ConfigMap")
    return yaml.safe_load(config_map["data"]["insight.yaml"])["gears"]["connectors"]["config"]["suspended_tenants"]


def _reconcile_suspended(*overrides: str) -> list[str]:
    (cron,) = _render_all(RECONCILE, "--values", str(TWO_TENANTS), *overrides)
    env = {
        entry["name"]: entry.get("value")
        for template in cron["spec"]["workflowSpec"]["templates"]
        for entry in (template.get("container") or {}).get("env", [])
    }
    return json.loads(env["INSIGHT_SUSPENDED_TENANTS"])


def test_a_suspended_tenant_gets_a_disabled_realm_and_a_flag_and_the_other_tenant_does_not() -> None:
    assert {realm: body["enabled"] for realm, body in _realms_with(*SUSPEND_A).items()} == {
        "tenant-a": False,
        "tenant-b": True,
    }
    hosts = _hosts(*SUSPEND_A)
    assert hosts["tenant-a.insight.example"]["suspended"] is True
    assert "suspended" not in hosts["tenant-b.insight.example"]
    assert all(body["enabled"] for body in _realms_with().values())
    assert not any("suspended" in entry for entry in _hosts().values())


def test_schedules_of_only_the_suspended_tenant_pause() -> None:
    assert _connectors_suspended(*SUSPEND_A) == [TENANT_A]
    assert _reconcile_suspended(*SUSPEND_A) == [TENANT_A]
    assert _connectors_suspended() == []
    assert _reconcile_suspended() == []


def test_a_suspension_change_restarts_the_authenticator() -> None:
    assert _hosts_checksum(*SUSPEND_A) != _hosts_checksum()
    assert _hosts_checksum() == _hosts_checksum()


def test_the_umbrella_renders_the_only_authenticator_deployment() -> None:
    result = _helm("charts/authenticator/templates/deployment.yaml", "--values", str(TWO_TENANTS))
    assert result.returncode != 0 and "could not find template" in result.stderr, result.stdout


@pytest.mark.parametrize("value", ["yes", "1"])
def test_suspended_must_be_a_boolean(value: str) -> None:
    result = _helm(REALMS, "--values", str(TWO_TENANTS), "--set-string", f"tenants[0].suspended={value}")
    assert result.returncode != 0
    assert "tenants[0].suspended must be true or false" in result.stderr


HOST_A = "tenant-a.insight.example"
HOST_B = "tenant-b.insight.example"
NAV_A = ("--set-json", 'tenants[0].settings={"frontend": {"nav": {"hide": ["zone:reports"]}}}')
NAV_B = ("--set-json", 'tenants[1].settings={"frontend": {"nav": {"planned": ["zone:aicost"], "hide": []}}}')


def test_each_tenant_host_carries_only_its_own_title_and_nav() -> None:
    hosts = _hosts(*NAV_A, *NAV_B)

    assert hosts[HOST_A]["display_name"] == "Tenant A"
    assert hosts[HOST_B]["display_name"] == "Tenant B"
    assert hosts[HOST_A]["settings"] == {"frontend": {"nav": {"hide": ["zone:reports"]}}}
    assert hosts[HOST_B]["settings"] == {"frontend": {"nav": {"planned": ["zone:aicost"], "hide": []}}}, (
        "an empty list is a value: tenant B hides nothing, whatever the install hides"
    )


def test_a_tenant_without_nav_settings_keeps_the_install_nav() -> None:
    hosts = _hosts(*NAV_A)

    assert "settings" not in hosts[HOST_B]
    assert not any("settings" in entry for entry in _hosts().values())


def test_a_tenant_without_a_display_name_gets_none() -> None:
    hosts = _hosts("--set", "tenants[1].displayName=")

    assert hosts[HOST_A]["display_name"] == "Tenant A"
    assert "display_name" not in hosts[HOST_B]


def test_a_nav_change_restarts_the_authenticator() -> None:
    assert _hosts_checksum(*NAV_A) != _hosts_checksum()


@pytest.mark.parametrize(
    ("case", "settings"),
    [
        ("not a list", '{"frontend": {"nav": {"hide": "zone:reports"}}}'),
        ("not a string", '{"frontend": {"nav": {"planned": [1]}}}'),
        ("unknown nav key", '{"frontend": {"nav": {"order": []}}}'),
        ("unknown frontend key", '{"frontend": {"metricsView": {"defaultMetrics": []}}}'),
    ],
)
def test_a_bad_frontend_setting_fails_the_render(case: str, settings: str) -> None:
    result = _helm(HOSTS_CONFIG_MAP, "--values", str(TWO_TENANTS), "--set-json", f"tenants[0].settings={settings}")

    assert result.returncode != 0, f"should fail: {case}"
    assert "values don't meet the specifications of the schema" in result.stderr, result.stderr
