"""Features that read the rows of every tenant need an install with one tenant (#4589).

insight-v3-core does not filter by tenant yet (#4379). The SQL explorer, the
SQL API and MCP `query_sql` run raw SQL, so they stay single-tenant (#4590,
#4593). The render refuses each of them when the install has more than one
tenant.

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

FEATURES = [
    pytest.param("global.insightV3Core.deploy", "insight-v3-core", "#4379", id="insight-v3-core"),
    pytest.param("global.sqlApi.enabled", "SQL explorer and SQL API", "#4590", id="sql-api"),
    pytest.param("global.mcp.enabled", "analytics MCP server", "#4593", id="mcp"),
]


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


@pytest.mark.parametrize(("flag", "feature", "issue"), FEATURES)
def test_two_tenants_refuse_a_feature_that_reads_every_tenant(
    chart_dependencies: None, flag: str, feature: str, issue: str
) -> None:
    result = _helm("--values", str(TWO_TENANTS), "--set", TENANT_A, "--set", f"{flag}=true")

    assert result.returncode != 0, f"should refuse {flag} with two tenants"
    assert feature in result.stderr, f"should name the feature {feature!r}: {result.stderr}"
    assert f"constructorfabric/insight{issue}" in result.stderr, f"should name issue {issue}: {result.stderr}"


@pytest.mark.parametrize(("flag", "feature", "issue"), FEATURES)
def test_one_tenant_keeps_a_feature_that_reads_every_tenant(
    chart_dependencies: None, flag: str, feature: str, issue: str
) -> None:
    result = _helm("--set", f"{flag}=true")

    assert result.returncode == 0, f"should render {flag} with one tenant: {result.stderr}"


def test_two_tenants_render_with_every_such_feature_off(chart_dependencies: None) -> None:
    result = _helm("--values", str(TWO_TENANTS), "--set", TENANT_A)

    assert result.returncode == 0, result.stderr
