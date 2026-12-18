from __future__ import annotations

import json
import os
import subprocess
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4

import pytest

SCRIPTS = Path(__file__).resolve().parents[1]


def test_sync_access_is_idempotent_and_only_syncs_are_memory_limited() -> None:
    url = os.environ.get("SYNC_TEST_CLICKHOUSE_URL")
    if not url:
        pytest.skip("Set SYNC_TEST_CLICKHOUSE_URL to a disposable ClickHouse server.")

    admin = os.environ["SYNC_TEST_CLICKHOUSE_USER"]
    admin_password = os.environ["SYNC_TEST_CLICKHOUSE_PASSWORD"]
    suffix = uuid4().hex
    user, database, bronze = f"sync_{suffix}", f"gold_{suffix}", f"bronze_{suffix}"
    password = "fixture';\\password"
    sync_settings = {
        "max_memory_usage_for_user": "25165824",
        "max_memory_usage": "8388608",
        "max_bytes_before_external_group_by": "4194304",
        "max_bytes_before_external_sort": "4194304",
        "max_bytes_ratio_before_external_group_by": "0",
        "max_bytes_ratio_before_external_sort": "0",
        "memory_usage_overcommit_max_wait_microseconds": "0",
    }

    def execute(query: str, *, sync: bool = False) -> str:
        headers = {
            "X-ClickHouse-User": user if sync else admin,
            "X-ClickHouse-Key": password if sync else admin_password,
        }
        # nosemgrep: python.lang.security.audit.dynamic-urllib-use-detected.dynamic-urllib-use-detected
        with urlopen(Request(url, data=query.encode(), headers=headers), timeout=15) as response:
            return response.read().decode().strip()

    env = os.environ | {
        "CLICKHOUSE_URL": url,
        "CLICKHOUSE_USER": admin,
        "CLICKHOUSE_PASSWORD": admin_password,
        "CLICKHOUSE_DATABASE": database,
        "CLICKHOUSE_PROVISION_ACCESS": "true",
        "CLICKHOUSE_SYNC_USER": user,
        "CLICKHOUSE_SYNC_PASSWORD": password,
        "CLICKHOUSE_SYNC_TOTAL_MEMORY_BYTES": sync_settings["max_memory_usage_for_user"],
        "CLICKHOUSE_SYNC_QUERY_MEMORY_BYTES": sync_settings["max_memory_usage"],
    }

    def bootstrap() -> None:
        result = subprocess.run(
            ["bash", str(SCRIPTS / "create-databases.sh")], env=env, capture_output=True, text=True, timeout=30
        )
        assert result.returncode == 0, result.stderr

    def account() -> tuple[str, str, str]:
        return (
            execute(f"SELECT id FROM system.users WHERE name = '{user}'"),
            execute(f"SHOW CREATE USER {user}"),
            execute(f"SHOW GRANTS FOR {user}"),
        )

    query = "SELECT length(groupArray(number)) FROM numbers(8000000)"
    try:
        bootstrap()
        exists = execute(f"SELECT count() FROM system.users WHERE name = '{user}'")
        assert exists == "1", "The database bootstrap must create the sync user."
        first = account()
        execute(f"GRANT CREATE DATABASE ON dbt_test__audit.* TO {user}")
        bootstrap()
        assert account() == first, "A re-run must restore the grants, without CREATE DATABASE on dbt_test__audit."

        names = ", ".join(f"'{name}'" for name in sync_settings)
        rows = execute(f"SELECT name, value FROM system.settings WHERE name IN ({names}) FORMAT JSONEachRow", sync=True)
        settings = dict((record["name"], record["value"]) for record in map(json.loads, rows.splitlines()))
        assert settings == sync_settings
        assert (
            execute("SELECT getSetting('max_memory_usage') SETTINGS max_memory_usage=67108864", sync=True) == "67108864"
        )
        with pytest.raises(HTTPError) as override:
            execute("SELECT 1 SETTINGS max_memory_usage_for_user=0", sync=True)
        assert "SETTING_CONSTRAINT_VIOLATION" in override.value.read().decode()

        execute(f"CREATE DATABASE {bronze}", sync=True)
        execute(f"CREATE TABLE {bronze}.test (id UInt64) ENGINE=MergeTree ORDER BY id", sync=True)
        execute(f"INSERT INTO {bronze}.test VALUES (1)", sync=True)
        execute(f"CREATE TABLE {database}.stage AS {bronze}.test", sync=True)
        execute(f"CREATE TABLE {database}.published AS {bronze}.test", sync=True)
        execute(f"EXCHANGE TABLES {database}.stage AND {database}.published", sync=True)
        with pytest.raises(HTTPError) as unrelated:
            execute("CREATE TABLE presentation.sync_test (id UInt64) ENGINE=Memory", sync=True)
        assert "ACCESS_DENIED" in unrelated.value.read().decode()

        with pytest.raises(HTTPError) as over_budget:
            execute(query + " SETTINGS max_memory_usage=134217728, max_threads=1", sync=True)
        error = over_budget.value.read().decode()
        assert "Code: 241" in error
        assert "User memory limit" in error or "(for user)" in error
        assert execute(query + " SETTINGS max_threads=1") == "8000000"
        query_keys = sync_settings.keys() - {
            "max_memory_usage_for_user",
            "memory_usage_overcommit_max_wait_microseconds",
        }
        names = ", ".join(f"'{name}'" for name in sorted(query_keys))
        settings_sql = f"SELECT name, value FROM system.settings WHERE name IN ({names}) ORDER BY name"
        del env["CLICKHOUSE_SYNC_QUERY_MEMORY_BYTES"]
        bootstrap()
        assert execute(settings_sql, sync=True) == execute(settings_sql)

        del env["CLICKHOUSE_SYNC_TOTAL_MEMORY_BYTES"]
        bootstrap()
        server = int(execute("SELECT value FROM system.server_settings WHERE name = 'max_server_memory_usage'"))
        assert execute("SELECT getSetting('max_memory_usage_for_user')", sync=True) == str(server * 3 // 5)
    finally:
        execute(f"DROP USER IF EXISTS {user}")
        execute(f"DROP DATABASE IF EXISTS {bronze}")
        execute(f"DROP DATABASE IF EXISTS {database}")


def test_a_missing_sync_password_stops_provisioning() -> None:
    env = {
        "PATH": os.environ["PATH"],
        "CLICKHOUSE_URL": "http://127.0.0.1:9",
        "CLICKHOUSE_USER": "admin",
        "CLICKHOUSE_PASSWORD": "admin-fixture",
        "CLICKHOUSE_SYNC_USER": "sync_fixture",
        "CLICKHOUSE_SYNC_PASSWORD": "",
    }
    result = subprocess.run(
        ["bash", str(SCRIPTS / "bootstrap-db/provision-sync-access.sh")],
        env=env,
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert result.returncode == 1
    assert "The ClickHouse sync password is missing from its Secret." in result.stderr


def _provision_with_memory_metrics(
    tmp_path: Path, metrics: str, *, cluster: bool = False, total: str = "", extra_env: dict[str, str] | None = None
) -> tuple[subprocess.CompletedProcess[str], list[str]]:
    bodies = tmp_path / "bodies"
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    curl = bin_dir / "curl"
    curl.write_text(
        "#!/bin/bash\n"
        'query="$(cat)"\n'
        'printf \'%s\\n;\\n\' "$query" >> "$QUERY_LOG"\n'
        'if [[ "$query" == *system.server_settings* ]]; then printf \'%s\\n\' "$MEMORY_METRICS"; fi\n'
    )
    curl.chmod(0o755)
    env = {
        "PATH": f"{bin_dir}:{os.environ['PATH']}",
        "QUERY_LOG": str(bodies),
        "MEMORY_METRICS": metrics,
        "CLICKHOUSE_URL": "http://clickhouse.invalid:8123",
        "CLICKHOUSE_USER": "admin",
        "CLICKHOUSE_PASSWORD": "admin-fixture",
        "CLICKHOUSE_DATABASE": "insight",
        "CLICKHOUSE_CLUSTER_MODE": str(cluster).lower(),
        "CLICKHOUSE_CLUSTER_NAME": "insight_cluster",
        "CLICKHOUSE_SYNC_USER": "sync_fixture",
        "CLICKHOUSE_SYNC_PASSWORD": "sync-fixture",
        "CLICKHOUSE_SYNC_TOTAL_MEMORY_BYTES": total,
        **(extra_env or {}),
    }
    result = subprocess.run(
        ["bash", str(SCRIPTS / "bootstrap-db/provision-sync-access.sh")],
        env=env,
        capture_output=True,
        text=True,
        timeout=30,
    )
    return result, bodies.read_text().split("\n;\n")


@pytest.mark.parametrize(
    ("metrics", "cluster", "total"),
    [
        ("10000000001\t0.9\t20000000000", False, 6000000000),
        ("12000000000\t0.9\t20000000000\n10000000001\t0.9\t20000000000", True, 6000000000),
        ("17999999999\t0.9\t20000000000", False, None),
        ("10000000001\t0.9\t20000000000\n17999999999\t0.9\t20000000000", True, None),
    ],
    ids=["limited", "limited-cluster", "unlimited", "one-unlimited-replica"],
)
def test_default_sync_memory_requires_a_limit_on_each_answering_server(
    tmp_path: Path, metrics: str, cluster: bool, total: int | None
) -> None:
    result, statements = _provision_with_memory_metrics(tmp_path, metrics, cluster=cluster)
    query = statements[0]
    assert "max_server_memory_usage" in query
    assert "max_server_memory_usage_to_ram_ratio" in query
    assert "system.asynchronous_metrics WHERE metric = 'OSMemoryTotal'" in query
    if cluster:
        assert "clusterAllReplicas('insight_cluster', view(" in query
        assert "SETTINGS skip_unavailable_shards = 1" in query

    if total is None:
        assert result.returncode == 1
        assert result.stderr.splitlines() == [
            "ClickHouse runs without a memory limit. Set clickhouse.syncUser.totalMemoryBytes."
        ]
        assert statements[1:] == [""]
    else:
        assert result.returncode == 0, result.stderr
        assert f"max_memory_usage_for_user = {total} CONST" in statements[1]


def test_an_explicit_sync_total_skips_the_server_memory_check(tmp_path: Path) -> None:
    result, statements = _provision_with_memory_metrics(tmp_path, "17999999999\t0.9\t20000000000", total="12345")

    assert result.returncode == 0, result.stderr
    assert all("system.server_settings" not in statement for statement in statements)
    assert "max_memory_usage_for_user = 12345 CONST" in statements[0]


@pytest.mark.parametrize(
    ("extra_env", "granted"),
    [({"CLICKHOUSE_DESTINATION_DATABASE": "default"}, "default"), ({}, "insight")],
    ids=["named", "app-database"],
)
def test_the_sync_user_may_create_and_drop_tables_in_the_destination_database(
    tmp_path: Path, extra_env: dict[str, str], granted: str
) -> None:
    result, statements = _provision_with_memory_metrics(tmp_path, "", total="12345", extra_env=extra_env)

    assert result.returncode == 0, result.stderr
    expected = (
        "GRANT CREATE DATABASE, SELECT, INSERT, CREATE TABLE, ALTER TABLE, DROP TABLE, TRUNCATE "
        f"ON `{granted}`.* TO `sync_fixture`"
    )
    assert expected in statements, f"should grant the destination database {granted!r}"


@pytest.mark.parametrize("cluster", [True, False], ids=["cluster", "standalone"])
def test_the_sync_user_may_sync_replicas_of_dbt_tables_only_in_cluster_mode(tmp_path: Path, cluster: bool) -> None:
    result, statements = _provision_with_memory_metrics(tmp_path, "", cluster=cluster, total="12345")

    assert result.returncode == 0, result.stderr
    granted = [statement for statement in statements if "SYSTEM SYNC REPLICA" in statement]
    if cluster:
        assert granted == [
            f"GRANT SYSTEM SYNC REPLICA ON `{target}`.* TO `sync_fixture`"
            for target in ("staging", "silver", "identity", "insight")
        ]
    else:
        assert granted == []


@pytest.mark.parametrize("cluster", [True, False], ids=["cluster", "standalone"])
def test_the_sync_user_may_count_replicas_only_in_cluster_mode(tmp_path: Path, cluster: bool) -> None:
    result, statements = _provision_with_memory_metrics(tmp_path, "", cluster=cluster, total="12345")

    assert result.returncode == 0, result.stderr
    granted = [statement for statement in statements if "system.replicas" in statement]
    if cluster:
        assert granted == ["GRANT SELECT(database, table, active_replicas) ON system.replicas TO `sync_fixture`"]
    else:
        assert granted == []
