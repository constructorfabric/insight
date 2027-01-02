"""Umbrella render-contract for insight-v3-core in the analytics pod.

`global.insightV3Core.deploy` puts three things in place at once: the v3 gear in
the analytics pod, the gateway's two v3 routes onto analytics, and the v3
settings from `analytics.v3`. A render that sets one of them and not the others
still exits 0, so each one is asserted here against the same values. The keys of
the removed standalone pod refuse to render.

Renders the umbrella from a synthetic values set, never from a gitops overlay.
"""

from __future__ import annotations

import re
import shutil
import subprocess
from pathlib import Path
from urllib.parse import urlsplit

import pytest
import yaml
from gitops_compose import GITOPS_VALUES, compose_secrets, run_composer

UMBRELLA = Path(__file__).resolve().parents[1]
TENANT_FIXTURE = UMBRELLA.parents[1] / "deploy/compose/keycloak/tests/two-tenants.values.yaml"
RELEASE = "ct"
TENANT = "3e1d5a65-434c-95b4-8c1b-eb8f53a39bab"
OTHER_TENANT = "0b6f1c0e-5a0e-4d8e-9f5e-2f0b9a1c7d11"

BASE = {
    "global.insightV3Core.deploy": "true",
    "global.mcp.enabled": "true",
    "global.mcp.publicUrl": "https://insight.example.test",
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
    "tenants[0].realm": "insight",
    "tenants[0].tenantId": TENANT,
    "tenants[0].host": "insight.example.test",
    "tenants[0].identityProviders[0].alias": "entra",
    "tenants[0].identityProviders[0].providerId": "oidc",
    "tenants[0].identityProviders[0].sourceType": "ms-entra",
    "tenants[0].identityProviders[0].externalIdClaim": "idp_sub",
    "tenants[0].identityProviders[0].config.issuer": "https://idp.example.test",
    "keycloak.deploy": "true",
    "keycloak.admin.existingSecret": "kc-admin",
    "keycloak.database.host": "m",
    "keycloak.database.username": "keycloak",
    "keycloak.database.passwordSecret.name": "kc-db",
    "keycloak.database.passwordSecret.key": "password",
    "keycloak.hostname": "https://insight.example.test/kc",
    "keycloakConfig.enabled": "true",
    "keycloakConfig.url": "https://insight.example.test/kc",
}
SERVICE_KEY = {"authenticator.serviceTokens.services.insight-v3.public_key_paths[0]": "insight-v3.pub.pem"}
WEBHOOK = "https://discord.example.test/api/webhooks/1/x"


@pytest.fixture(scope="session")
def umbrella() -> Path:
    done = subprocess.run(
        ["helm", "dependency", "update", str(UMBRELLA)], capture_output=True, text=True, timeout=300, check=False
    )
    assert done.returncode == 0, done.stderr
    return UMBRELLA


def render(umbrella: Path, overrides: dict[str, str]) -> subprocess.CompletedProcess[str]:
    args = ["helm", "template", RELEASE, str(umbrella)]
    for key, value in {**BASE, **overrides}.items():
        args += ["--set", f"{key}={value}"]
    return subprocess.run(args, capture_output=True, text=True, timeout=300, check=False)


def rendered(umbrella: Path, **overrides: str) -> list[dict]:
    done = render(umbrella, overrides)
    assert done.returncode == 0, done.stderr
    return [doc for doc in yaml.safe_load_all(done.stdout) if doc]


def refused(umbrella: Path, **overrides: str) -> str:
    done = render(umbrella, overrides)
    assert done.returncode != 0, "render should have failed"
    return done.stderr


def named(docs: list[dict], kind: str, name: str) -> dict | None:
    found = [doc for doc in docs if doc.get("kind") == kind and doc["metadata"]["name"] == name]
    assert len(found) <= 1, f"{kind}/{name} rendered {len(found)} times"
    return found[0] if found else None


def v3_objects(docs: list[dict]) -> list[str]:
    return [
        f"{doc['kind']}/{doc['metadata']['name']}"
        for doc in docs
        if doc["metadata"]["name"].startswith(f"{RELEASE}-v3-core")
    ]


def analytics_container(docs: list[dict]) -> dict:
    deployment = named(docs, "Deployment", f"{RELEASE}-analytics")
    assert deployment is not None
    return deployment["spec"]["template"]["spec"]["containers"][0]


def analytics_gears(docs: list[dict]) -> dict:
    configmap = named(docs, "ConfigMap", f"{RELEASE}-analytics-gears-config")
    assert configmap is not None
    return yaml.safe_load(configmap["data"]["analytics.yaml"])["gears"]


def migrate_job(docs: list[dict]) -> dict:
    job = named(docs, "Job", f"{RELEASE}-analytics-migrate")
    assert job is not None
    return job["spec"]["template"]["spec"]["containers"][0]


def gateway_routes(docs: list[dict]) -> dict[str, dict]:
    configmap = named(docs, "ConfigMap", f"{RELEASE}-gateway-routes")
    assert configmap is not None
    routes = yaml.safe_load(configmap["data"]["routes.yaml"])["routes"]
    return {route["prefix"]: route for route in routes}


def env_from(container: dict) -> list[str]:
    return [ref["secretRef"]["name"] for ref in container.get("envFrom", []) if "secretRef" in ref]


def env_values(container: dict) -> dict[str, str]:
    return {entry["name"]: entry.get("value", "") for entry in container.get("env", [])}


def config_secret(docs: list[dict]) -> dict[str, str]:
    secret = named(docs, "Secret", "insight-v3-core-config")
    assert secret is not None
    return secret["stringData"]


def test_no_standalone_v3_object_renders(umbrella: Path) -> None:
    assert v3_objects(rendered(umbrella)) == []


@pytest.mark.parametrize(
    ("values", "message"),
    [
        ({"global.insightV3Core.inAnalytics": "false"}, "global.insightV3Core.inAnalytics: false is removed"),
        ({"insightV3Core.databaseName": "insight_v3"}, "insightV3Core is removed"),
        ({"insightV3Core.existingSecret": "v3-config"}, "Move existingSecret to analytics.v3"),
    ],
)
def test_the_settings_of_the_standalone_pod_refuse_to_render(umbrella: Path, values: dict, message: str) -> None:
    assert message in refused(umbrella, **values), f"should refuse: {values}"


def test_in_analytics_true_still_renders_until_every_install_drops_it(umbrella: Path) -> None:
    docs = rendered(umbrella, **{"global.insightV3Core.inAnalytics": "true"})

    assert "insight-v3-core" in analytics_gears(docs)


def test_both_v3_routes_go_to_analytics(umbrella: Path) -> None:
    routes = gateway_routes(rendered(umbrella))

    assert routes["/api/v3"]["upstream"] == f"http://{RELEASE}-analytics:8081"
    assert routes["/api/v3"]["rewrite_prefix"] == "/v3"
    assert "strip_prefix" not in routes["/api/v3"]
    assert routes["/api/v3"]["api_tokens"] is True
    assert routes["/mcp/v3"]["upstream"] == f"http://{RELEASE}-analytics:8086"
    assert routes["/mcp/v3"]["mcp_scope"] == "mcp:author"
    assert routes["/mcp/v3"]["api_tokens"] is True


def test_only_the_batch_ingest_path_of_v3_takes_a_larger_body(umbrella: Path) -> None:
    routes = gateway_routes(rendered(umbrella))

    assert routes["/api/v3"]["body_limits"] == [{"path": "/v1/raw-data/batch", "max_bytes": 9437184}]
    others = [prefix for prefix, route in routes.items() if "body_limits" in route and prefix != "/api/v3"]
    assert others == []


def test_the_gear_prefix_is_the_prefix_the_gateway_rewrites_to(umbrella: Path) -> None:
    docs = rendered(umbrella)

    gear = analytics_gears(docs)["insight-v3-core"]["config"]
    assert gear["route_prefix"] == gateway_routes(docs)["/api/v3"]["rewrite_prefix"]


def test_the_analytics_pod_takes_the_v3_secret_and_its_own_clickhouse_login(umbrella: Path) -> None:
    container = analytics_container(rendered(umbrella))

    assert "insight-v3-core-config" in env_from(container)
    login = {entry["name"]: entry for entry in container["env"]}
    assert login["APP__gears__insight_v3_core__config__clickhouse_user"]["value"] == "insight_v3"
    assert login["APP__gears__insight_v3_core__config__clickhouse_password"]["valueFrom"]["secretKeyRef"] == {
        "name": "insight-db-creds",
        "key": "clickhouse-v3-password",
    }
    assert login["APP__gears__analytics__config__clickhouse_user"]["value"] == "presentation"


@pytest.mark.parametrize(("values", "hosts_v3"), [({"global.insightV3Core.deploy": "false"}, False), ({}, True)])
def test_the_seed_finds_the_v3_gear_in_the_analytics_config_map(
    umbrella: Path, values: dict[str, str], hosts_v3: bool
) -> None:
    configmap = named(rendered(umbrella, **values), "ConfigMap", f"{RELEASE}-analytics-gears-config")
    assert configmap is not None
    labels = configmap["metadata"]["labels"]
    seed_match = re.search(r"^[ \t]+insight-v3-core:[ \t]*$", configmap["data"]["analytics.yaml"], re.MULTILINE)

    assert labels["app.kubernetes.io/name"] == "analytics"
    assert labels["app.kubernetes.io/instance"] == RELEASE
    assert (seed_match is not None) is hosts_v3, f"deploy={hosts_v3}"


def test_both_mcp_paths_go_to_the_one_mcp_listener_of_the_analytics_pod(umbrella: Path) -> None:
    docs = rendered(umbrella, **{"global.mcp.enabled": "true"})
    routes = gateway_routes(docs)
    port = urlsplit(routes["/mcp/v3"]["upstream"]).port

    assert urlsplit(routes["/mcp"]["upstream"]).port == port
    container = analytics_container(docs)
    assert {"name": "mcp", "containerPort": port, "protocol": "TCP"} in container["ports"]
    assert analytics_gears(docs)["analytics"]["config"]["mcp"]["bind_addr"] == f"0.0.0.0:{port}"
    assert not any("insight_v3_core__config__mcp" in name for name in env_values(container))
    service = named(docs, "Service", f"{RELEASE}-analytics")
    assert service is not None
    assert {"port": port, "targetPort": "mcp", "protocol": "TCP", "name": "mcp"} in service["spec"]["ports"]


def test_with_query_sql_off_the_gateway_routes_only_mcp_v3(umbrella: Path) -> None:
    routes = gateway_routes(rendered(umbrella, **{"global.mcp.enabled": "true", "global.mcp.querySql": "false"}))

    assert "/mcp" not in routes, sorted(routes)
    assert routes["/mcp/v3"]["upstream"] == f"http://{RELEASE}-analytics:8086"


@pytest.mark.parametrize(("query_sql", "provisioned"), [("true", True), ("false", False)])
def test_the_clickhouse_hook_provisions_the_mcp_reader_only_for_query_sql(
    umbrella: Path, query_sql: str, provisioned: bool
) -> None:
    docs = rendered(umbrella, **{"global.mcp.enabled": "true", "global.mcp.querySql": query_sql})
    jobs = [doc for doc in docs if doc.get("kind") == "Job" and doc["metadata"]["name"].endswith("-clickhouse-migrate")]
    assert len(jobs) == 1, [doc["metadata"]["name"] for doc in docs if doc.get("kind") == "Job"]
    env = {item["name"]: item for item in jobs[0]["spec"]["template"]["spec"]["containers"][0]["env"]}

    assert env["MCP_ENABLED"]["value"] == str(provisioned).lower(), f"querySql={query_sql}"
    assert ("CLICKHOUSE_MCP_PASSWORD" in env) is provisioned, f"querySql={query_sql}"


def test_the_migrate_hook_runs_the_v3_migrations_with_the_migrate_login(umbrella: Path) -> None:
    container = migrate_job(rendered(umbrella))

    assert "insight-v3-core:" in container["command"][-1]
    assert "route_prefix: /v3" in container["command"][-1]
    refs = env_from(container)
    assert refs.index("insight-v3-core-migrate-env") > refs.index("insight-v3-core-config")


def test_deploy_off_leaves_analytics_without_any_v3_part(umbrella: Path) -> None:
    docs = rendered(umbrella, **{"global.insightV3Core.deploy": "false"})

    container = analytics_container(docs)
    assert "insight-v3-core-config" not in env_from(container)
    assert not [name for name in env_values(container) if "insight_v3_core" in name]
    assert "insight-v3-core" not in migrate_job(docs)["command"][-1]


def test_deploy_off_turns_the_v3_gear_off_in_analytics_too(umbrella: Path) -> None:
    docs = rendered(umbrella, **{"global.insightV3Core.deploy": "false"})

    assert v3_objects(docs) == []
    assert "insight-v3-core" not in analytics_gears(docs)
    assert "/api/v3" not in gateway_routes(docs)
    assert "/mcp/v3" not in gateway_routes(docs)


def test_the_service_key_under_analytics_mounts_the_key_and_renders_the_scoring_credential(umbrella: Path) -> None:
    docs = rendered(umbrella, **SERVICE_KEY, **{"analytics.v3.serviceKey.secret": "v3-key"})

    pod = named(docs, "Deployment", f"{RELEASE}-analytics")["spec"]["template"]["spec"]
    (volume,) = [volume for volume in pod["volumes"] if volume["name"] == "v3-service-key"]
    assert volume["secret"]["secretName"] == "v3-key"
    assert {"name": "v3-service-key", "mountPath": "/keys", "readOnly": True} in pod["containers"][0]["volumeMounts"]
    assert config_secret(docs)["APP__gears__insight_v3_core__config__service_private_key_path"] == (
        "/keys/insight-v3.key.pem"
    )


def test_the_service_key_check_names_the_analytics_block(umbrella: Path) -> None:
    stderr = refused(umbrella, **{"analytics.v3.serviceKey.secret": "v3-key"})

    assert "analytics.v3.serviceKey.secret is set" in stderr


def test_alerts_under_analytics_reach_the_pod_and_the_config_secret(umbrella: Path) -> None:
    docs = rendered(
        umbrella,
        **{
            "analytics.v3.alerts.enabled": "true",
            "analytics.v3.alerts.redis.host": "redis",
            "analytics.v3.alerts.destinations.ops.provider": "discord",
            "analytics.v3.alerts.destinations.ops.webhook_url": WEBHOOK,
        },
    )

    assert env_values(analytics_container(docs))["APP__gears__insight_v3_core__config__alerts__redis_url"] == (
        "redis://redis:6379"
    )
    assert config_secret(docs)["APP__gears__insight_v3_core__config__alerts__destinations__ops__webhook_url"] == WEBHOOK


def test_an_uppercase_destination_under_analytics_names_its_own_path(umbrella: Path) -> None:
    stderr = refused(
        umbrella,
        **{
            "analytics.v3.alerts.enabled": "true",
            "analytics.v3.alerts.redis.host": "redis",
            "analytics.v3.alerts.destinations.Ops.provider": "discord",
        },
    )
    assert "analytics.v3.alerts.destinations.Ops must be a lowercase name" in stderr


def test_an_install_with_two_tenants_runs_v3_and_scores_each_tenant(umbrella: Path) -> None:
    docs = rendered(
        umbrella,
        **{
            "tenants[1].realm": "other",
            "tenants[1].tenantId": OTHER_TENANT,
            "tenants[1].host": "other.example.test",
            "tenants[1].identityProviders[0].alias": "entra",
            "tenants[1].identityProviders[0].providerId": "oidc",
            "tenants[1].identityProviders[0].sourceType": "ms-entra",
            "tenants[1].identityProviders[0].externalIdClaim": "idp_sub",
            "tenants[1].identityProviders[0].config.issuer": "https://idp.example.test",
            "global.mcp.querySql": "false",
        },
    )

    assert "insight-v3-core" in analytics_gears(docs)
    platform = named(docs, "ConfigMap", f"{RELEASE}-platform")
    assert platform is not None
    scored = platform["data"]["APP__gears__insight_v3_core__config__scoring_nightly__tenants"]
    assert set(scored.split(",")) == {TENANT, OTHER_TENANT}, scored


@pytest.mark.skipif(shutil.which("yq") is None, reason="compose-app-secrets.sh needs yq")
def test_the_gitops_composer_reads_the_v3_settings_the_chart_reads(tmp_path: Path) -> None:
    analytics = {
        **GITOPS_VALUES["analytics"],
        "v3": {"existingSecret": "v3-config", "serviceKey": {"secret": "v3-key"}},
    }
    tenant = yaml.safe_load(TENANT_FIXTURE.read_text())["tenants"][0]
    values = {
        **GITOPS_VALUES,
        "tenants": [tenant],
        "global": {"insightV3Core": {"deploy": True}},
        "analytics": analytics,
    }

    config = compose_secrets(values, tmp_path)["v3-config"]

    assert config["APP__gears__insight_v3_core__config__service_private_key_path"] == "/keys/insight-v3.key.pem"
    assert config["APP__gears__insight_v3_core__config__tenant_id"] == tenant["tenantId"]


@pytest.mark.skipif(shutil.which("yq") is None, reason="compose-app-secrets.sh needs yq")
@pytest.mark.parametrize(
    ("extra", "message"),
    [
        ({}, "analytics.v3.existingSecret is empty"),
        ({"insightV3Core": {"existingSecret": "v3-config"}}, "insightV3Core and global.insightV3Core.inAnalytics"),
        (
            {"global": {"insightV3Core": {"deploy": True, "inAnalytics": False}}},
            "insightV3Core and global.insightV3Core.inAnalytics",
        ),
    ],
)
def test_the_gitops_composer_refuses_v3_values_it_cannot_compose(tmp_path: Path, extra: dict, message: str) -> None:
    tenant = yaml.safe_load(TENANT_FIXTURE.read_text())["tenants"][0]
    values = {**GITOPS_VALUES, "tenants": [tenant], "global": {"insightV3Core": {"deploy": True}}, **extra}

    result = run_composer(values, tmp_path)

    assert result.returncode != 0, f"should refuse: {extra}"
    assert message in result.stderr


@pytest.mark.skipif(shutil.which("yq") is None, reason="compose-app-secrets.sh needs yq")
def test_the_gitops_composer_gives_the_install_tenant_without_a_service_key(tmp_path: Path) -> None:
    tenant = yaml.safe_load(TENANT_FIXTURE.read_text())["tenants"][0]
    values = {
        **GITOPS_VALUES,
        "tenants": [tenant],
        "global": {"insightV3Core": {"deploy": True}},
        "analytics": {
            **GITOPS_VALUES["analytics"],
            "v3": {"existingSecret": "v3-config", "serviceKey": {"secret": ""}},
        },
    }

    config = compose_secrets(values, tmp_path)["v3-config"]

    assert "APP__gears__insight_v3_core__config__service_private_key_path" not in config
    assert config["APP__gears__insight_v3_core__config__tenant_id"] == tenant["tenantId"]


def test_the_nightly_scoring_tenants_reach_the_analytics_pod_outside_any_secret(umbrella: Path) -> None:
    key = "APP__gears__insight_v3_core__config__scoring_nightly__tenants"
    docs = rendered(umbrella)

    platform = named(docs, "ConfigMap", f"{RELEASE}-platform")
    assert platform is not None
    assert platform["data"][key] == TENANT
    assert key not in config_secret(docs)
    loads = analytics_container(docs).get("envFrom", [])
    assert {"configMapRef": {"name": f"{RELEASE}-platform", "optional": True}} in loads


def test_the_nightly_scoring_tenants_are_absent_without_v3(umbrella: Path) -> None:
    docs = rendered(umbrella, **{"global.insightV3Core.deploy": "false"})

    platform = named(docs, "ConfigMap", f"{RELEASE}-platform")
    assert platform is not None
    assert "APP__gears__insight_v3_core__config__scoring_nightly__tenants" not in platform["data"]


def test_the_service_key_check_refuses_a_principal_that_cannot_score_the_install_tenant(umbrella: Path) -> None:
    stderr = refused(
        umbrella,
        **SERVICE_KEY,
        **{
            "analytics.v3.serviceKey.secret": "v3-key",
            "authenticator.serviceTokens.services.insight-v3.tenants[0]": OTHER_TENANT,
        },
    )

    assert f"does not list the tenant {TENANT}" in stderr


def pod_annotations(docs: list[dict], name: str) -> dict[str, str]:
    deployment = named(docs, "Deployment", name)
    assert deployment is not None, name
    return deployment["spec"]["template"]["metadata"].get("annotations", {})


def test_a_change_of_the_tenants_rolls_the_analytics_pod(umbrella: Path) -> None:
    key = "checksum/known-tenants"
    other_tenant = {"authenticator.oidc.defaultTenantId": OTHER_TENANT, "tenants[0].tenantId": OTHER_TENANT}

    before = rendered(umbrella)
    after = rendered(umbrella, **other_tenant)

    assert pod_annotations(before, f"{RELEASE}-analytics")[key] != pod_annotations(after, f"{RELEASE}-analytics")[key]


def test_a_suspended_tenant_gets_no_nightly_scoring_and_the_suspension_rolls_the_pod(umbrella: Path) -> None:
    prefix = "APP__gears__insight_v3_core__config__scoring_nightly__"
    suspended = {"tenants[0].suspended": "true"}

    active = rendered(umbrella)
    after = rendered(umbrella, **suspended)

    data = named(after, "ConfigMap", f"{RELEASE}-platform")["data"]
    assert data[f"{prefix}tenants"] == ""
    assert data[f"{prefix}enabled"] == "false", "v3 refuses to start with the nightly job on and no tenant"
    assert f"{prefix}enabled" not in named(active, "ConfigMap", f"{RELEASE}-platform")["data"]
    key = "checksum/known-tenants"
    assert pod_annotations(active, f"{RELEASE}-analytics")[key] != pod_annotations(after, f"{RELEASE}-analytics")[key]


def test_without_v3_no_pod_rolls_on_a_change_of_the_tenants(umbrella: Path) -> None:
    docs = rendered(umbrella, **{"global.insightV3Core.deploy": "false"})

    assert "checksum/known-tenants" not in pod_annotations(docs, f"{RELEASE}-analytics")


REDIS_URL = "APP__gears__insight_v3_core__config__alerts__redis_url"
REDIS_PASSWORD = "APP__gears__insight_v3_core__config__alerts__redis_password"
ALERTS_ON = {"analytics.v3.alerts.enabled": "true", "analytics.v3.alerts.redis.host": "redis"}


def test_no_v3_alerts_setting_renders_while_alerts_are_off(umbrella: Path) -> None:
    env = env_values(analytics_container(rendered(umbrella)))

    assert [name for name in env if "__alerts__" in name] == []


def test_the_v3_redis_password_arrives_as_its_own_setting_and_never_inside_the_url(umbrella: Path) -> None:
    container = analytics_container(rendered(umbrella, **ALERTS_ON))

    (entry,) = [entry for entry in container["env"] if entry["name"] == REDIS_PASSWORD]
    assert entry["valueFrom"]["secretKeyRef"] == {"name": "insight-db-creds", "key": "redis-password"}
    assert "value" not in entry
    assert env_values(container)[REDIS_URL] == "redis://redis:6379"


def test_an_empty_v3_redis_password_secret_connects_without_a_password(umbrella: Path) -> None:
    env = env_values(
        analytics_container(rendered(umbrella, **ALERTS_ON, **{"analytics.v3.alerts.redis.passwordSecret": ""}))
    )

    assert REDIS_PASSWORD not in env
    assert env[REDIS_URL] == "redis://redis:6379"


def test_v3_alerts_without_a_redis_host_refuse_to_render(umbrella: Path) -> None:
    stderr = refused(umbrella, **{"analytics.v3.alerts.enabled": "true"})

    assert "v3.alerts.redis.host is required" in stderr
