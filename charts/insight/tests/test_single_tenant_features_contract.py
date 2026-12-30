"""Features that can show the rows of one tenant to another need one tenant (#4589).

The SQL explorer, the SQL API and the MCP tool `query_sql` run raw SQL, so they
stay single-tenant (#4590). v3 alert destinations belong to the install, not to
a tenant, so v3 alerts stay single-tenant too (#4777). The render refuses each
of them when the install has more than one tenant. insight-v3-core filters every
read by tenant, so an install with more than one tenant keeps it (#4379). An MCP
server with no tool set is refused in every install (#4593).

Run: pytest charts/insight/tests
"""

from __future__ import annotations

import subprocess
from pathlib import Path

import pytest

CHART = Path(__file__).resolve().parents[1]
TWO_TENANTS = CHART.parents[1] / "deploy/compose/keycloak/tests/two-tenants.values.yaml"
VALIDATED = "templates/platform-config.yaml"
TENANT_A = "authenticator.oidc.defaultTenantId=aaaaaaaa-0000-4000-8000-00000000000a"

ALERTS = (
    "global.insightV3Core.deploy=true",
    "analytics.v3.alerts.enabled=true",
    "analytics.v3.alerts.redis.host=alerts-redis.example.test",
)

FEATURES = [
    pytest.param(("global.sqlApi.enabled=true",), "SQL explorer and SQL API", "#4590", id="sql-api"),
    pytest.param(("global.mcp.enabled=true",), "MCP tool query_sql", "#4590", id="mcp-query-sql"),
    pytest.param(ALERTS, "insight-v3-core alerts", "#4777", id="v3-alerts"),
]


def _sets(flags: tuple[str, ...]) -> list[str]:
    return [arg for flag in flags for arg in ("--set", flag)]


@pytest.fixture(scope="session")
def chart_dependencies() -> None:
    result = subprocess.run(
        ["helm", "dependency", "update", str(CHART)], capture_output=True, text=True, timeout=300, check=False
    )
    assert result.returncode == 0, result.stderr


def _helm(*overrides: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [
            "helm", "template", "contract-test", str(CHART),
            "--values", str(CHART / "tests" / "values.yaml"),
            "--set", "global.mcp.publicUrl=https://app.example.test",
            *overrides,
            "--show-only", VALIDATED,
        ],
        capture_output=True, text=True, timeout=300, check=False,
    )  # fmt: skip


@pytest.mark.parametrize(("flags", "feature", "issue"), FEATURES)
def test_two_tenants_refuse_a_feature_that_reads_every_tenant(
    chart_dependencies: None, flags: tuple[str, ...], feature: str, issue: str
) -> None:
    result = _helm("--values", str(TWO_TENANTS), "--set", TENANT_A, *_sets(flags))

    assert result.returncode != 0, f"should refuse {flags} with two tenants"
    assert feature in result.stderr, f"should name the feature {feature!r}: {result.stderr}"
    assert f"constructorfabric/insight{issue}" in result.stderr, f"should name issue {issue}: {result.stderr}"


@pytest.mark.parametrize(("flags", "feature", "issue"), FEATURES)
def test_one_tenant_keeps_a_feature_that_reads_every_tenant(
    chart_dependencies: None, flags: tuple[str, ...], feature: str, issue: str
) -> None:
    result = _helm(*_sets(flags))

    assert result.returncode == 0, f"should render {flags} with one tenant: {result.stderr}"


def test_two_tenants_render_with_every_such_feature_off(chart_dependencies: None) -> None:
    result = _helm("--values", str(TWO_TENANTS), "--set", TENANT_A)

    assert result.returncode == 0, result.stderr


def test_two_tenants_keep_insight_v3_core_and_its_mcp_tools(chart_dependencies: None) -> None:
    result = _helm(
        "--values", str(TWO_TENANTS), "--set", TENANT_A,
        "--set", "global.insightV3Core.deploy=true",
        "--set", "global.mcp.enabled=true", "--set", "global.mcp.querySql=false",
    )  # fmt: skip

    assert result.returncode == 0, result.stderr


def test_two_tenants_refuse_the_mcp_server_because_it_has_no_tool_set(chart_dependencies: None) -> None:
    result = _helm(
        "--values", str(TWO_TENANTS), "--set", TENANT_A,
        "--set", "global.mcp.enabled=true", "--set", "global.mcp.querySql=false",
    )  # fmt: skip

    assert result.returncode != 0, "should refuse an MCP server with no tool set"
    assert "global.mcp.enabled needs a tool set" in result.stderr, result.stderr


@pytest.mark.parametrize(
    ("query_sql", "v3", "renders"), [("true", "false", True), ("false", "true", True), ("false", "false", False)]
)
def test_the_mcp_server_renders_only_with_a_tool_set(
    chart_dependencies: None, query_sql: str, v3: str, renders: bool
) -> None:
    result = _helm(
        "--set", "global.mcp.enabled=true",
        "--set", f"global.mcp.querySql={query_sql}",
        "--set", f"global.insightV3Core.deploy={v3}",
    )  # fmt: skip

    assert (result.returncode == 0) is renders, f"querySql={query_sql} v3={v3}: {result.stderr}"


def test_two_tenants_refuse_the_mcp_server_with_query_sql_on(chart_dependencies: None) -> None:
    result = _helm(
        "--values", str(TWO_TENANTS), "--set", TENANT_A,
        "--set", "global.mcp.enabled=true", "--set", "global.mcp.querySql=true",
    )  # fmt: skip

    assert result.returncode != 0, "should refuse query_sql with two tenants"
    assert "global.mcp.querySql" in result.stderr, result.stderr
    assert "constructorfabric/insight#4590" in result.stderr, result.stderr
