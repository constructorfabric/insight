"""The per-tenant read quota (#4391): off by default, and its limits reach both
hook Jobs that run create-databases.sh."""

from __future__ import annotations

import subprocess
from pathlib import Path

import pytest
import yaml

CHART = Path(__file__).resolve().parents[1]
PREFIX = "CLICKHOUSE_TENANT_QUOTA_"


def helm(*sets: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [
            "helm",
            "template",
            "contract",
            str(CHART),
            "-f",
            str(CHART / "tests/values.yaml"),
            "--set",
            ",".join(["clickhouse.username=example-admin", *sets]),
        ],
        check=False,
        capture_output=True,
        text=True,
    )


def quota_env(*sets: str) -> dict[str, dict[str, str]]:
    result = helm(*sets)
    assert result.returncode == 0, result.stderr
    jobs = {}
    for doc in yaml.safe_load_all(result.stdout):
        if not doc or doc["kind"] != "Job":
            continue
        env = {
            entry["name"]: entry.get("value")
            for container in doc["spec"]["template"]["spec"]["containers"]
            for entry in container.get("env") or []
            if entry["name"].startswith(PREFIX)
        }
        if env:
            jobs[doc["metadata"]["name"]] = env
    return jobs


@pytest.fixture(scope="module", autouse=True)
def dependencies() -> None:
    subprocess.run(["helm", "dependency", "build", str(CHART), "--skip-refresh"], check=True, capture_output=True)


def test_the_quota_is_off_by_default_in_both_hook_jobs() -> None:
    jobs = quota_env()

    assert sorted(jobs) == ["contract-clickhouse-databases", "contract-clickhouse-migrate"], jobs
    for name, env in jobs.items():
        assert env == {f"{PREFIX}ENABLED": "false", f"{PREFIX}INTERVAL_SECS": "60"}, name


def test_only_the_limits_an_operator_sets_reach_the_script() -> None:
    jobs = quota_env(
        "clickhouse.tenantQuota.enabled=true",
        "clickhouse.tenantQuota.intervalSecs=3600",
        "clickhouse.tenantQuota.maxQueries=1000",
        "clickhouse.tenantQuota.maxReadBytes=500000000000",
    )

    for name, env in jobs.items():
        assert env == {
            f"{PREFIX}ENABLED": "true",
            f"{PREFIX}INTERVAL_SECS": "3600",
            f"{PREFIX}MAX_QUERIES": "1000",
            f"{PREFIX}MAX_READ_BYTES": "500000000000",
        }, name


def test_a_zero_limit_reaches_the_script_which_refuses_it() -> None:
    jobs = quota_env("clickhouse.tenantQuota.enabled=true", "clickhouse.tenantQuota.maxQueries=0")

    for name, env in jobs.items():
        assert env[f"{PREFIX}MAX_QUERIES"] == "0", name


@pytest.mark.parametrize(
    ("sets", "reason"),
    [
        (["clickhouse.tenantQuota.enabled=yes"], "must be true or false"),
        (
            [
                "clickhouse.tenantQuota.enabled=true",
                "clickhouse.tenantQuota.maxQueries=10",
                "clickhouse.provisionAccess=false",
            ],
            "needs clickhouse.provisionAccess",
        ),
    ],
)
def test_a_quota_that_would_be_silently_off_fails_the_render(sets: list[str], reason: str) -> None:
    result = helm(*sets)

    assert result.returncode != 0, f"should refuse: {sets!r}"
    assert reason in result.stderr, result.stderr
