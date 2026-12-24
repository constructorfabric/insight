"""The tenant delete hook Job gets the tenants of the chart, and runs only when an operator names a tenant (#4390).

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
JOB = "templates/tenant-delete-job.yaml"
TENANT_A = "aaaaaaaa-0000-4000-8000-00000000000a"
TENANT_B = "bbbbbbbb-0000-4000-8000-00000000000b"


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
            *overrides,
            "--show-only", JOB,
        ],
        capture_output=True, text=True, timeout=300, check=False,
    )  # fmt: skip


def _tenants(*, suspended: str | None = None, only: str | None = None) -> list[dict]:
    tenants = yaml.safe_load(TWO_TENANTS.read_text())["tenants"]
    for tenant in tenants:
        tenant["suspended"] = tenant["tenantId"] == suspended
    return [tenant for tenant in tenants if only is None or tenant["tenantId"] == only]


def _values(tmp_path: Path, tenants: list[dict], install_tenant: str) -> str:
    path = tmp_path / "tenants.values.yaml"
    values = yaml.safe_load(TWO_TENANTS.read_text())
    values["tenants"] = tenants
    values["authenticator"]["oidc"] = {"defaultTenantId": install_tenant}
    path.write_text(yaml.safe_dump(values))
    return str(path)


def _container(result: subprocess.CompletedProcess[str]) -> dict:
    assert result.returncode == 0, result.stderr
    (job,) = [doc for doc in yaml.safe_load_all(result.stdout) if doc]
    return job["spec"]["template"]["spec"]["containers"][0]


def _env(container: dict) -> dict[str, str]:
    return {item["name"]: item.get("value", "") for item in container["env"]}


@pytest.mark.usefixtures("chart_dependencies")
def test_no_job_renders_while_no_tenant_is_named() -> None:
    result = _helm()

    assert result.returncode != 0 and "could not find template" in result.stderr, result.stderr


@pytest.mark.usefixtures("chart_dependencies")
@pytest.mark.parametrize(
    ("apply", "args"), [("false", ["--tenant", TENANT_A]), ("true", ["--tenant", TENANT_A, "--apply"])]
)
def test_the_job_deletes_only_with_apply(tmp_path: Path, apply: str, args: list[str]) -> None:
    values = _values(tmp_path, _tenants(suspended=TENANT_A, only=TENANT_A), TENANT_A)

    container = _container(
        _helm("--values", values, "--set", f"tenantDelete.tenantId={TENANT_A}", "--set", f"tenantDelete.apply={apply}")
    )

    assert container["args"] == args


@pytest.mark.usefixtures("chart_dependencies")
def test_the_job_gets_every_tenant_and_only_the_suspended_ones_as_suspended(tmp_path: Path) -> None:
    values = _values(tmp_path, _tenants(suspended=TENANT_A), TENANT_A)

    env = _env(_container(_helm("--values", values, "--set", f"tenantDelete.tenantId={TENANT_A}")))

    assert json.loads(env["INSIGHT_TENANTS"]) == [TENANT_A, TENANT_B]
    assert json.loads(env["INSIGHT_SUSPENDED_TENANTS"]) == [TENANT_A]


@pytest.mark.usefixtures("chart_dependencies")
def test_the_install_tenant_counts_as_a_tenant(tmp_path: Path) -> None:
    install = "00000000-0000-4000-8000-000000000001"
    values = _values(tmp_path, _tenants(suspended=TENANT_A, only=TENANT_A), install)

    env = _env(_container(_helm("--values", values, "--set", f"tenantDelete.tenantId={TENANT_A}")))

    assert json.loads(env["INSIGHT_TENANTS"]) == [install, TENANT_A]


@pytest.mark.usefixtures("chart_dependencies")
@pytest.mark.parametrize("tenant", ["AAAAAAAA-0000-4000-8000-00000000000A", "acme", "aaaaaaaa"])
def test_a_tenant_that_is_not_a_lowercase_uuid_fails_the_render(tenant: str) -> None:
    result = _helm("--set", f"tenantDelete.tenantId={tenant}")

    assert result.returncode != 0, f"should refuse {tenant!r}"


def _secret_ref(container: dict, name: str) -> dict | None:
    (item,) = [item for item in container["env"] if item["name"] == name]
    return item.get("valueFrom", {}).get("secretKeyRef")


@pytest.mark.usefixtures("chart_dependencies")
def test_the_job_reaches_the_redis_of_every_v3_queue(tmp_path: Path) -> None:
    v3 = "analytics.v3"
    # The chart refuses v3 in an install with two tenants (#4379).
    values = _values(tmp_path, _tenants(suspended=TENANT_A, only=TENANT_A), TENANT_A)

    container = _container(
        _helm(
            "--values", values,
            "--set", f"tenantDelete.tenantId={TENANT_A}",
            "--set", "global.insightV3Core.deploy=true",
            "--set", f"{v3}.alerts.enabled=true",
            "--set", f"{v3}.alerts.redis.host=alerts-redis.example.test",
        )
    )  # fmt: skip

    env = _env(container)
    assert env["V3_SCORING_REDIS_URL"] == "redis://redis.example.test:6379"
    assert env["V3_ALERTS_REDIS_URL"] == "redis://alerts-redis.example.test:6379"
    assert _secret_ref(container, "V3_SCORING_REDIS_PASSWORD") == {
        "name": "insight-db-creds", "key": "redis-password", "optional": True,
    }  # fmt: skip
    assert _secret_ref(container, "V3_ALERTS_REDIS_PASSWORD") == {"name": "insight-db-creds", "key": "redis-password"}


@pytest.mark.usefixtures("chart_dependencies")
@pytest.mark.parametrize(
    ("flags", "absent"),
    [
        (["--set", "global.insightV3Core.deploy=false"], {"V3_SCORING_REDIS_URL", "V3_ALERTS_REDIS_URL"}),
        (
            ["--set", "global.insightV3Core.deploy=true", "--set", "analytics.v3.alerts.enabled=false"],
            {"V3_ALERTS_REDIS_URL"},
        ),
    ],
)
def test_the_job_gets_no_redis_of_a_queue_the_install_does_not_run(
    tmp_path: Path, flags: list[str], absent: set[str]
) -> None:
    values = _values(tmp_path, _tenants(suspended=TENANT_A, only=TENANT_A), TENANT_A)

    env = _env(_container(_helm("--values", values, "--set", f"tenantDelete.tenantId={TENANT_A}", *flags)))

    assert not absent & env.keys(), f"should not render: {absent & env.keys()}"
