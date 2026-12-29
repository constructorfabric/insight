"""Integration test: one ClickHouse user per service, each with the narrowest
grants (bootstrap-db/provision-service-users.sh).

Starts its own disposable ClickHouse in Docker, at the pinned server version,
runs the real provisioning script against it, then drives each user through
the statements its service issues and through the ones it must not. Skipped
without a Docker daemon.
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
PROVISION_SCRIPT = BOOTSTRAP_DIR / "provision-service-users.sh"
REVOKE_V3_SCRIPT = PROVISION_SCRIPT.with_name("revoke-v3-access.sh")
CH_USER = "insight"
CH_PASSWORD = "insight-test"
SERVER_START_TIMEOUT_SECS = 60
SERVER: dict[str, str] = {}
APP_DB = "insight"
SYNC_USER = "sync_example"
SYNC_PASSWORD = "sync-example"
BRONZE_DB = "bronze_example"

PASSWORDS = {
    "insight_connectors": ("CLICKHOUSE_CONNECTORS_PASSWORD", "connectors';\\Example"),
    "insight_v3": ("CLICKHOUSE_V3_PASSWORD", "v3';\\Example"),
    "insight_identity": ("CLICKHOUSE_IDENTITY_PASSWORD", "identity';\\Example"),
    "insight_reconcile": ("CLICKHOUSE_RECONCILE_PASSWORD", "reconcile';\\Example"),
}

FIXTURE = [
    "CREATE DATABASE IF NOT EXISTS identity",
    "CREATE DATABASE IF NOT EXISTS ingestion_history",
    "CREATE DATABASE IF NOT EXISTS insight_datasets",
    f"CREATE DATABASE IF NOT EXISTS {APP_DB}",
    f"CREATE DATABASE IF NOT EXISTS {BRONZE_DB}",
    "CREATE TABLE IF NOT EXISTS identity.identity_inputs (insight_tenant_id String, v String) ENGINE=MergeTree ORDER BY v",
    "CREATE TABLE identity.identity_persons (insight_tenant_id String, p String)"
    " ENGINE=MergeTree PARTITION BY insight_tenant_id ORDER BY p",
    "CREATE TABLE IF NOT EXISTS identity.account_assignment (x String) ENGINE=MergeTree ORDER BY x",
    "CREATE TABLE IF NOT EXISTS ingestion_history.sync_events (event String, job String) ENGINE=MergeTree ORDER BY job",
    "CREATE TABLE IF NOT EXISTS ingestion_history.connector_removals (source_id String) ENGINE=MergeTree ORDER BY source_id",
    "CREATE TABLE IF NOT EXISTS ingestion_history.other (x String) ENGINE=MergeTree ORDER BY x",
    f"CREATE TABLE IF NOT EXISTS {BRONZE_DB}.events (insight_tenant_id String, insight_source_id String)"
    " ENGINE=MergeTree ORDER BY insight_source_id",
    f"CREATE VIEW IF NOT EXISTS {APP_DB}.bronze_insert_events AS"
    " SELECT insight_tenant_id FROM merge(REGEXP('^bronze_'), '.*')",
    "CREATE TABLE IF NOT EXISTS insight_datasets.owned (x UInt8) ENGINE=MergeTree ORDER BY x",
]

ALLOWED = [
    ("insight_connectors", "SELECT count() FROM ingestion_history.sync_events"),
    ("insight_connectors", "SELECT count() FROM ingestion_history.connector_removals"),
    ("insight_connectors", f"SELECT count() FROM {APP_DB}.bronze_insert_events"),
    ("insight_connectors", "SELECT count() FROM system.query_log"),
    ("insight_v3", "CREATE TABLE insight_datasets.declared_probe (x UInt8) ENGINE=MergeTree ORDER BY x"),
    ("insight_v3", "INSERT INTO insight_datasets.declared_probe VALUES (1)"),
    ("insight_v3", "SELECT count() FROM insight_datasets.declared_probe"),
    (
        "insight_v3",
        "ALTER TABLE insight_datasets.declared_probe MODIFY SETTING non_replicated_deduplication_window = 1000",
    ),
    ("insight_v3", "DROP TABLE insight_datasets.declared_probe"),
    ("insight_identity", "SELECT count() FROM identity.identity_inputs"),
    (
        "insight_identity",
        "CREATE TABLE identity.identity_persons_staging_probe (insight_tenant_id String, p String)"
        " ENGINE=MergeTree PARTITION BY insight_tenant_id ORDER BY p",
    ),
    ("insight_identity", "INSERT INTO identity.identity_persons_staging_probe VALUES ('t', 'x')"),
    (
        "insight_identity",
        "ALTER TABLE identity.identity_persons REPLACE PARTITION 't' FROM identity.identity_persons_staging_probe",
    ),
    ("insight_identity", "EXCHANGE TABLES identity.identity_persons_staging_probe AND identity.identity_persons"),
    ("insight_identity", "DROP TABLE identity.identity_persons_staging_probe"),
    ("insight_reconcile", "SELECT count() FROM ingestion_history.sync_events"),
    ("insight_reconcile", "INSERT INTO ingestion_history.sync_events VALUES ('sweep.completed', '1')"),
    (
        "insight_reconcile",
        "ALTER TABLE ingestion_history.sync_events UPDATE event = 'closed' WHERE job = '1' SETTINGS mutations_sync = 2",
    ),
    ("insight_reconcile", "INSERT INTO ingestion_history.connector_removals VALUES ('example-main')"),
    ("insight_reconcile", "SELECT source_id FROM ingestion_history.connector_removals"),
    ("insight_reconcile", f"SELECT DISTINCT insight_tenant_id FROM {BRONZE_DB}.events LIMIT 2"),
]

DENIED = [
    ("insight_connectors", "INSERT INTO ingestion_history.sync_events VALUES ('a', 'b')"),
    ("insight_connectors", "SELECT count() FROM identity.identity_inputs"),
    ("insight_connectors", "SELECT count() FROM ingestion_history.other"),
    ("insight_v3", "CREATE TABLE identity.made_up (x UInt8) ENGINE=MergeTree ORDER BY x"),
    ("insight_v3", "SELECT count() FROM identity.identity_inputs"),
    ("insight_v3", "CREATE DATABASE made_up"),
    ("insight_v3", "CREATE DATABASE IF NOT EXISTS insight_datasets"),
    ("insight_v3", "ALTER TABLE insight_datasets.owned DELETE WHERE 1"),
    ("insight_v3", "SYSTEM SYNC REPLICA identity.identity_inputs"),
    ("insight_v3", "ALTER TABLE identity.identity_inputs MODIFY SETTING non_replicated_deduplication_window = 1000"),
    ("insight_identity", "DROP TABLE identity.account_assignment"),
    ("insight_identity", "INSERT INTO identity.identity_inputs VALUES ('t', 'x')"),
    ("insight_identity", "CREATE TABLE identity.made_up (x UInt8) ENGINE=MergeTree ORDER BY x"),
    ("insight_identity", f"SELECT count() FROM {BRONZE_DB}.events"),
    ("insight_identity", "CREATE DATABASE IF NOT EXISTS identity"),
    ("insight_reconcile", "DROP TABLE ingestion_history.sync_events"),
    ("insight_reconcile", "ALTER TABLE ingestion_history.sync_events DELETE WHERE 1"),
    ("insight_reconcile", "SELECT count() FROM ingestion_history.other"),
    ("insight_reconcile", "ALTER TABLE ingestion_history.connector_removals DELETE WHERE 1"),
    ("insight_connectors", "INSERT INTO ingestion_history.connector_removals VALUES ('example-main')"),
    ("insight_reconcile", f"INSERT INTO {BRONZE_DB}.events VALUES ('t', 's')"),
    ("insight_reconcile", "CREATE DATABASE IF NOT EXISTS ingestion_history"),
]


def _server_image() -> str:
    for line in (BOOTSTRAP_DIR / "pins.env").read_text().splitlines():
        name, _, value = line.partition("=")
        if name == "CLICKHOUSE_SERVER_IMAGE":
            return value
    raise AssertionError("pins.env names no CLICKHOUSE_SERVER_IMAGE")


def _docker(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(["docker", *args], capture_output=True, text=True, timeout=300)


@pytest.fixture(scope="module")
def clickhouse() -> Iterator[str]:
    """A ClickHouse this module owns: started here, removed with its data afterwards."""
    if not (shutil.which("docker") and shutil.which("bash") and shutil.which("curl")):
        pytest.skip("needs docker, bash and curl")
    if _docker("info").returncode != 0:
        pytest.skip("no Docker daemon")

    name = f"insight-service-users-test-{uuid.uuid4().hex[:12]}"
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
        f"CLICKHOUSE_DB={APP_DB}",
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
        yield SERVER["url"]
    finally:
        _docker("rm", "-f", "-v", name)


def _query(sql: str, *, user: str, password: str) -> tuple[bool, str]:
    url = SERVER["url"] + "/"
    req = urllib.request.Request(
        url, data=sql.encode(), headers={"X-ClickHouse-User": user, "X-ClickHouse-Key": password}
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


def _as(user: str, sql: str) -> tuple[bool, str]:
    return _query(sql, user=user, password=PASSWORDS[user][1])


def _run(script: Path, **overrides: str) -> subprocess.CompletedProcess[str]:
    env = {
        **os.environ,
        "CLICKHOUSE_URL": SERVER["url"],
        "CLICKHOUSE_USER": CH_USER,
        "CLICKHOUSE_PASSWORD": CH_PASSWORD,
        "CLICKHOUSE_DATABASE": APP_DB,
        "CLICKHOUSE_SYNC_USER": SYNC_USER,
        **dict(PASSWORDS.values()),
        **overrides,
    }
    return subprocess.run(["bash", str(script)], env=env, capture_output=True, text=True, timeout=60)


def _provision(**overrides: str) -> subprocess.CompletedProcess[str]:
    return _run(PROVISION_SCRIPT, **overrides)


@pytest.fixture(scope="module")
def provisioned(clickhouse: str) -> None:
    for sql in FIXTURE:
        ok, resp = _admin(sql)
        assert ok, f"fixture statement failed: {sql!r}: {resp}"
    assert _admin(f"CREATE USER IF NOT EXISTS {SYNC_USER} IDENTIFIED BY '{SYNC_PASSWORD}'")[0]
    assert _query("SELECT 'sync stage'", user=SYNC_USER, password=SYNC_PASSWORD)[0]
    assert _admin("SELECT 'admin query'")[0]
    _admin("SYSTEM FLUSH LOGS")

    result = _provision()
    assert result.returncode == 0, f"provisioning failed: {result.stdout}\n{result.stderr}"


def test_each_service_user_runs_the_statements_its_service_issues(provisioned: None) -> None:
    for user, sql in ALLOWED:
        ok, resp = _as(user, sql)
        assert ok, f"{user} should be allowed: {sql!r}: {resp}"


@pytest.mark.parametrize(("user", "sql"), DENIED)
def test_each_service_user_is_refused_outside_its_service(provisioned: None, user: str, sql: str) -> None:
    ok, resp = _as(user, sql)
    assert not ok, f"{user} should be refused: {sql!r}"
    assert "ACCESS_DENIED" in resp, resp


def test_the_dataset_writer_may_sync_the_replicas_of_a_dataset_table(provisioned: None) -> None:
    _, resp = _as("insight_v3", "SYSTEM SYNC REPLICA insight_datasets.owned")
    assert "ACCESS_DENIED" not in resp, resp


def test_a_rerun_converges_a_rotated_password(provisioned: None) -> None:
    rotated = "v3-rotated';\\Example"
    try:
        assert _provision(CLICKHOUSE_V3_PASSWORD=rotated).returncode == 0
        assert _query("SELECT 1", user="insight_v3", password=rotated)[0], "the new password should log in"
        assert not _as("insight_v3", "SELECT 1")[0], "the old password should no longer log in"
    finally:
        _provision()


def test_turning_the_assistant_off_strips_the_dataset_writer(provisioned: None) -> None:
    create = "CREATE TABLE insight_datasets.declared_probe (x UInt8) ENGINE=MergeTree ORDER BY x"
    try:
        result = _run(REVOKE_V3_SCRIPT)
        assert result.returncode == 0, f"{result.stdout}\n{result.stderr}"
        ok, resp = _as("insight_v3", create)
        assert not ok, "a disabled insight-v3-core must not keep DDL in insight_datasets"
        assert "ACCESS_DENIED" in resp, resp
    finally:
        _admin("DROP TABLE IF EXISTS insight_datasets.declared_probe")
        _provision()


def test_connectors_read_only_the_query_log_of_the_sync_user(provisioned: None) -> None:
    ok, users = _as("insight_connectors", "SELECT DISTINCT user FROM system.query_log ORDER BY user FORMAT TSV")
    assert ok, users
    assert users.split() == [SYNC_USER], f"should see only the sync user's queries, saw: {users.split()}"
    ok, admin_view = _admin("SELECT DISTINCT user FROM system.query_log ORDER BY user FORMAT TSV")
    assert ok and CH_USER in admin_view.split(), "the policy must not hide rows from other readers"


def test_without_a_sync_user_connectors_read_no_query_log_row(provisioned: None) -> None:
    try:
        assert _provision(CLICKHOUSE_SYNC_USER="").returncode == 0
        ok, rows = _as("insight_connectors", "SELECT count() FROM system.query_log")
        assert ok, rows
        assert rows.strip() == "0", "internal queries log an empty user; none of them may show"
    finally:
        _provision()


def test_analytics_reads_gold_in_an_app_database_with_a_custom_name(provisioned: None) -> None:
    custom = "gold_custom"
    password = "presentation-example"
    assert _admin(f"CREATE DATABASE IF NOT EXISTS {custom}")[0]
    assert _admin(f"CREATE TABLE IF NOT EXISTS {custom}.metric (x UInt8) ENGINE=MergeTree ORDER BY x")[0]
    result = _run(
        PROVISION_SCRIPT.with_name("provision-presentation-access.sh"),
        CLICKHOUSE_DATABASE=custom,
        CLICKHOUSE_PRESENTATION_PASSWORD=password,
    )
    assert result.returncode == 0, f"{result.stdout}\n{result.stderr}"
    ok, resp = _query(f"SELECT count() FROM {custom}.metric", user="presentation", password=password)
    assert ok, f"presentation should read gold in {custom}: {resp}"
    ok, resp = _query(f"INSERT INTO {custom}.metric VALUES (1)", user="presentation", password=password)
    assert not ok and "ACCESS_DENIED" in resp, "gold must stay read-only"


V3_READER = "insight_v3_reader"
V3_READER_PASSWORD = "reader';\\Example"
PROVISION_V3_SCRIPT = PROVISION_SCRIPT.with_name("provision-v3-access.sh")

READER_ALLOWED = [
    f"SELECT count() FROM {APP_DB}.reader_probe",
    "SELECT count() FROM silver.reader_probe",
    "SELECT count() FROM insight_datasets.owned",
    "SELECT count() FROM identity.identity_persons",
    "SELECT count() FROM system.tables WHERE database = 'silver'",
    "SELECT count() FROM system.columns WHERE database = 'silver'",
]

READER_DENIED = [
    f"SELECT count() FROM {BRONZE_DB}.events",
    "SELECT count() FROM bronze_added_later.events",
    "SELECT count() FROM staging.reader_probe",
    "SELECT count() FROM system.query_log",
    "SELECT count() FROM system.users",
    f"INSERT INTO {APP_DB}.reader_probe VALUES (1)",
    "INSERT INTO insight_datasets.owned VALUES (1)",
]


@pytest.fixture(scope="module")
def reader(provisioned: None) -> None:
    for sql in [
        f"CREATE TABLE IF NOT EXISTS {APP_DB}.reader_probe (x UInt8) ENGINE=MergeTree ORDER BY x",
        "CREATE DATABASE IF NOT EXISTS silver",
        "CREATE TABLE IF NOT EXISTS silver.reader_probe (x UInt8) ENGINE=MergeTree ORDER BY x",
        "CREATE DATABASE IF NOT EXISTS staging",
        "CREATE TABLE IF NOT EXISTS staging.reader_probe (x UInt8) ENGINE=MergeTree ORDER BY x",
        # An install provisioned before #4600 gave the role every table.
        "CREATE ROLE IF NOT EXISTS insight_v3_ro",
        "GRANT SELECT ON *.* TO insight_v3_ro",
        "INSERT INTO identity.identity_persons VALUES ('tenant-a', 'person-a')",
    ]:
        ok, resp = _admin(sql)
        assert ok, f"fixture statement failed: {sql!r}: {resp}"

    result = _run(PROVISION_V3_SCRIPT, CLICKHOUSE_V3_READER_PASSWORD=V3_READER_PASSWORD)
    assert result.returncode == 0, f"{result.stdout}\n{result.stderr}"
    # A connector adds a bronze database after the deploy provisioned the role.
    for sql in [
        "CREATE DATABASE IF NOT EXISTS bronze_added_later",
        "CREATE TABLE IF NOT EXISTS bronze_added_later.events (x UInt8) ENGINE=MergeTree ORDER BY x",
    ]:
        ok, resp = _admin(sql)
        assert ok, f"fixture statement failed: {sql!r}: {resp}"


@pytest.mark.parametrize("sql", READER_ALLOWED)
def test_the_metric_reader_reads_every_database_but_bronze_staging_and_system(reader: None, sql: str) -> None:
    ok, resp = _query(sql, user=V3_READER, password=V3_READER_PASSWORD)
    assert ok, f"{V3_READER} should read: {sql!r}: {resp}"


@pytest.mark.parametrize("sql", READER_DENIED)
def test_the_metric_reader_is_refused_bronze_staging_system_data_and_writes(reader: None, sql: str) -> None:
    ok, resp = _query(sql, user=V3_READER, password=V3_READER_PASSWORD)
    assert not ok, f"{V3_READER} should be refused: {sql!r}"
    assert "ACCESS_DENIED" in resp, resp


def test_the_metric_reader_may_bind_a_read_to_a_tenant(reader: None) -> None:
    sql = "SELECT count() FROM identity.identity_persons"
    settings = (
        "additional_table_filters={'identity.identity_persons':'insight_tenant_id = \\'nobody\\''}&quota_key=nobody"
    )
    url = SERVER["url"] + "/?" + urllib.parse.quote(settings, safe="=&")
    req = urllib.request.Request(
        url, data=sql.encode(), headers={"X-ClickHouse-User": V3_READER, "X-ClickHouse-Key": V3_READER_PASSWORD}
    )
    # nosemgrep: python.lang.security.audit.dynamic-urllib-use-detected.dynamic-urllib-use-detected
    with urllib.request.urlopen(req, timeout=30) as resp:  # noqa: S310 (the URL is the test's own container)
        assert resp.read().decode().strip() == "0", "the filter keeps the rows of tenant-a out"
    ok, unfiltered = _query(sql, user=V3_READER, password=V3_READER_PASSWORD)
    assert ok and unfiltered.strip() != "0", unfiltered
