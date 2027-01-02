"""Integration test: the per-tenant read quota (bootstrap-db/provision-tenant-quota.sh).

Starts its own disposable ClickHouse in Docker, at the pinned server version,
runs the real script against it, then reads as a service user under two quota
keys. Skipped without a Docker daemon.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from collections.abc import Iterator
from pathlib import Path

import pytest

BOOTSTRAP_DIR = Path(__file__).resolve().parent.parent / "bootstrap-db"
SCRIPT = BOOTSTRAP_DIR / "provision-tenant-quota.sh"
CH_USER = "insight"
CH_PASSWORD = "insight-test"
SERVER_START_TIMEOUT_SECS = 60
SERVER: dict[str, str] = {}
USERS = {"presentation": "presentation-example", "insight_identity": "identity-example"}
TENANT_A = "a0000000-0000-4000-8000-000000004391"
TENANT_B = "b0000000-0000-4000-8000-000000004391"
READ = "SELECT count() FROM quota_probe.facts"
SELECTS_PER_INTERVAL = 2


def _server_image() -> str:
    for line in (BOOTSTRAP_DIR / "pins.env").read_text().splitlines():
        name, _, value = line.partition("=")
        if name == "CLICKHOUSE_SERVER_IMAGE":
            return value
    raise AssertionError("pins.env names no CLICKHOUSE_SERVER_IMAGE")


def _docker(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(["docker", *args], capture_output=True, text=True, timeout=300)


def _query(sql: str, *, user: str, password: str, quota_key: str | None = None) -> tuple[bool, str]:
    params = f"?{urllib.parse.urlencode({'quota_key': quota_key})}" if quota_key else ""
    req = urllib.request.Request(
        f"{SERVER['url']}/{params}",
        data=sql.encode(),
        headers={"X-ClickHouse-User": user, "X-ClickHouse-Key": password},
    )
    try:
        # nosemgrep: python.lang.security.audit.dynamic-urllib-use-detected.dynamic-urllib-use-detected
        with urllib.request.urlopen(req, timeout=30) as resp:  # noqa: S310 (the URL is the test's own container)
            return True, resp.read().decode()
    except urllib.error.HTTPError as e:
        return False, e.read().decode()
    except (urllib.error.URLError, ConnectionError) as e:
        return False, str(e)


def _admin(sql: str) -> tuple[bool, str]:
    return _query(sql, user=CH_USER, password=CH_PASSWORD)


def _as(user: str, quota_key: str | None = None) -> tuple[bool, str]:
    return _query(READ, user=user, password=USERS[user], quota_key=quota_key)


def _provision(**env: str) -> subprocess.CompletedProcess[str]:
    full = {
        **os.environ,
        "CLICKHOUSE_URL": SERVER["url"],
        "CLICKHOUSE_USER": CH_USER,
        "CLICKHOUSE_PASSWORD": CH_PASSWORD,
        **env,
    }
    return subprocess.run(["bash", str(SCRIPT)], env=full, capture_output=True, text=True, timeout=60)


def _enable(**limits: str) -> None:
    result = _provision(CLICKHOUSE_TENANT_QUOTA_ENABLED="true", CLICKHOUSE_TENANT_QUOTA_INTERVAL_SECS="3600", **limits)
    assert result.returncode == 0, f"{result.stdout}\n{result.stderr}"


@pytest.fixture(scope="module")
def clickhouse() -> Iterator[str]:
    """A ClickHouse this module owns: started here, removed with its data afterwards."""
    if not (shutil.which("docker") and shutil.which("bash") and shutil.which("curl")):
        pytest.skip("needs docker, bash and curl")
    if _docker("info").returncode != 0:
        pytest.skip("no Docker daemon")

    name = f"insight-tenant-quota-test-{uuid.uuid4().hex[:12]}"
    started = _docker(
        "run",
        "-d",
        "--rm",
        "--name",
        name,
        "-p",
        "127.0.0.1::8123",
        "-e",
        f"CLICKHOUSE_USER={CH_USER}",
        "-e",
        f"CLICKHOUSE_PASSWORD={CH_PASSWORD}",
        "-e",
        "CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT=1",
        _server_image(),
    )
    assert started.returncode == 0, started.stderr
    try:
        port = _docker("port", name, "8123/tcp").stdout.split()[0].rpartition(":")[2]
        SERVER["url"] = f"http://127.0.0.1:{port}"
        deadline = time.monotonic() + SERVER_START_TIMEOUT_SECS
        while not _admin("SELECT 1")[0]:
            assert time.monotonic() < deadline, f"ClickHouse did not answer in {SERVER_START_TIMEOUT_SECS} s"
            time.sleep(0.5)
        for sql in [
            "CREATE DATABASE quota_probe",
            "CREATE TABLE quota_probe.facts (insight_tenant_id UUID, id UInt64) ENGINE = MergeTree ORDER BY id",
            f"INSERT INTO quota_probe.facts VALUES ('{TENANT_A}', 1), ('{TENANT_B}', 2)",
            *(f"CREATE USER {user} IDENTIFIED BY '{password}'" for user, password in USERS.items()),
            f"GRANT SELECT ON quota_probe.facts TO {', '.join(USERS)}",
        ]:
            ok, resp = _admin(sql)
            assert ok, f"fixture statement failed: {sql!r}: {resp}"
        yield SERVER["url"]
    finally:
        _docker("rm", "-f", "-v", name)


def test_a_tenant_that_spends_its_bucket_leaves_the_other_tenant_reading(clickhouse: str) -> None:
    _enable(CLICKHOUSE_TENANT_QUOTA_MAX_QUERY_SELECTS=str(SELECTS_PER_INTERVAL))

    for _ in range(SELECTS_PER_INTERVAL):
        assert _as("presentation", TENANT_A)[0]
    ok, refused = _as("presentation", TENANT_A)

    assert not ok
    assert "Code: 201." in refused and "for 3600s" in refused, refused
    assert _as("presentation", TENANT_B)[0], "another tenant keeps its own bucket"
    assert not _as("insight_identity", TENANT_A)[0], "one tenant has one bucket across the services"
    assert _as("insight_identity", TENANT_B)[0]


def test_a_statement_without_a_tenant_spends_the_bucket_of_its_user(clickhouse: str) -> None:
    _enable(CLICKHOUSE_TENANT_QUOTA_MAX_QUERY_SELECTS=str(SELECTS_PER_INTERVAL))

    for _ in range(SELECTS_PER_INTERVAL):
        assert _as("insight_identity")[0]

    assert not _as("insight_identity")[0]
    assert _as("insight_identity", TENANT_A)[0], "a tenant read keeps its own bucket"


def test_turning_the_quota_off_drops_it(clickhouse: str) -> None:
    _enable(CLICKHOUSE_TENANT_QUOTA_MAX_QUERY_SELECTS="1")
    assert _as("presentation", TENANT_A)[0]
    assert not _as("presentation", TENANT_A)[0]

    result = _provision(CLICKHOUSE_TENANT_QUOTA_ENABLED="false")

    assert result.returncode == 0, result.stderr
    assert _admin("SELECT count() FROM system.quotas WHERE name = 'insight_tenant'")[1].strip() == "0"
    assert _as("presentation", TENANT_A)[0]


def test_only_existing_service_users_hold_the_quota(clickhouse: str) -> None:
    _enable(CLICKHOUSE_TENANT_QUOTA_MAX_QUERIES="1000")

    ok, holders = _admin("SELECT arraySort(apply_to_list) FROM system.quotas WHERE name = 'insight_tenant'")

    assert ok, holders
    assert holders.strip() == "['insight_identity','presentation']"


def test_a_reader_under_a_configured_name_holds_the_quota(clickhouse: str) -> None:
    ok, resp = _admin("CREATE USER metrics_ro IDENTIFIED BY 'reader-example'")
    assert ok, resp
    try:
        _enable(CLICKHOUSE_TENANT_QUOTA_MAX_QUERIES="1000", CLICKHOUSE_V3_READER_USER="metrics_ro")

        ok, holders = _admin("SELECT arraySort(apply_to_list) FROM system.quotas WHERE name = 'insight_tenant'")

        assert ok, holders
        assert holders.strip() == "['insight_identity','metrics_ro','presentation']"
    finally:
        _admin("DROP USER IF EXISTS metrics_ro")


@pytest.mark.parametrize(
    "env",
    [
        {},
        {"CLICKHOUSE_TENANT_QUOTA_MAX_QUERIES": "0"},
        {"CLICKHOUSE_TENANT_QUOTA_MAX_QUERIES": "10; DROP USER presentation"},
        {"CLICKHOUSE_TENANT_QUOTA_MAX_QUERIES": "10", "CLICKHOUSE_TENANT_QUOTA_INTERVAL_SECS": "1 hour"},
    ],
)
def test_an_enabled_quota_without_a_valid_limit_stops_the_deploy(clickhouse: str, env: dict[str, str]) -> None:
    result = _provision(CLICKHOUSE_TENANT_QUOTA_ENABLED="true", **env)

    assert result.returncode != 0, f"should refuse: {env!r}"
    assert "ERROR:" in result.stderr, result.stderr
