"""One set of ClickHouse query bounds for every service that queries ClickHouse.

`global.clickhouseQuery` reaches the gear config of each service as
`clickhouse_query`. A key that no value sets is not rendered, so the service
keeps the default of the insight-clickhouse library.
"""

from __future__ import annotations

import re

import pytest
import yaml
from conftest import TENANT, UMBRELLA, UMBRELLA_BASE, render

CLICKHOUSE_GEARS = {"analytics": "analytics", "connectors": "connectors", "identityResolution": "identity-resolution"}
# The analytics ConfigMap also carries the insight-v3-core gear, which takes the bounds of analytics.
HOSTED_GEARS = {"analytics": ["analytics", "insight-v3-core"]}
GEARS = {gear for service in CLICKHOUSE_GEARS for gear in HOSTED_GEARS.get(service, [CLICKHOUSE_GEARS[service]])}

SOURCE = re.compile(r"# Source: insight/(?:charts/([^/]+)/templates/configmap\.yaml|templates/(connectors)\.yaml)")


def rendered_bounds(stdout: str) -> dict[str, object]:
    """Map each ClickHouse gear to the `clickhouse_query` its config renders."""
    bounds: dict[str, object] = {}
    for doc in stdout.split("\n---\n"):
        source = SOURCE.search(doc)
        if not source:
            continue
        service = source.group(1) or source.group(2)
        if service not in CLICKHOUSE_GEARS:
            continue
        manifest = yaml.safe_load(doc)
        if manifest.get("kind") != "ConfigMap":
            continue
        for body in manifest["data"].values():
            gears = yaml.safe_load(body)["gears"]
            for name in HOSTED_GEARS.get(service, [CLICKHOUSE_GEARS[service]]):
                bounds[name] = gears[name]["config"].get("clickhouse_query")
    return bounds


def render_bounds(*extra: str) -> dict[str, object]:
    tenant = ["--set", f"authenticator.oidc.defaultTenantId={TENANT}"]
    code, stdout, stderr = render(UMBRELLA, *UMBRELLA_BASE, *tenant, *extra)
    assert code == 0, stderr
    bounds = rendered_bounds(stdout)
    assert set(bounds) == GEARS, f"gears rendered: {sorted(bounds)}"
    return bounds


@pytest.mark.usefixtures("umbrella_deps")
def test_an_install_that_sets_no_bound_keeps_the_library_defaults() -> None:
    bounds = render_bounds()

    assert bounds == dict.fromkeys(GEARS), bounds


@pytest.mark.usefixtures("umbrella_deps")
def test_the_global_bounds_reach_every_clickhouse_service() -> None:
    bounds = render_bounds(
        "--set",
        "global.clickhouseQuery.timeoutSecs=60",
        "--set",
        "global.clickhouseQuery.maxThreads=2",
        "--set",
        "global.clickhouseQuery.maxMemoryBytes=3221225472",
    )

    expected = {"timeout_secs": 60, "max_threads": 2, "max_memory_bytes": 3221225472}
    for gear, rendered in bounds.items():
        assert rendered == expected, f"should render the global bounds: {gear}"


@pytest.mark.usefixtures("umbrella_deps")
def test_a_service_bound_overrides_the_global_one_for_that_service_only() -> None:
    bounds = render_bounds(
        "--set", "global.clickhouseQuery.maxThreads=2", "--set", "identityResolution.clickhouseQuery.maxThreads=8"
    )

    for gear, rendered in bounds.items():
        expected = 8 if gear == "identity-resolution" else 2
        assert rendered == {"max_threads": expected}, f"should render {expected} threads: {gear}"


@pytest.mark.usefixtures("umbrella_deps")
@pytest.mark.parametrize(
    "value",
    [
        "global.clickhouseQuery.maxMemoryBytes=3Gi",
        "global.clickhouseQuery.maxThreads=0",
        "global.clickhouseQuery.maxThread=2",
        *(f"{service}.clickhouseQuery.timeoutSecs=0" for service in CLICKHOUSE_GEARS),
        *(f"{service}.clickhouseQuery.maxMemoryBytes=3Gi" for service in CLICKHOUSE_GEARS),
    ],
)
def test_helm_refuses_a_bound_the_service_cannot_run(value: str) -> None:
    tenant = ["--set", f"authenticator.oidc.defaultTenantId={TENANT}"]
    code, _, stderr = render(UMBRELLA, *UMBRELLA_BASE, *tenant, "--set", value)

    assert code != 0, f"should refuse: {value!r}"
    assert "schema" in stderr, f"should refuse by the values schema: {value!r}: {stderr}"
