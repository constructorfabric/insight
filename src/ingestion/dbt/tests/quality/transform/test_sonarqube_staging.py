import json
import os
import subprocess
import sys
from collections.abc import Iterator
from contextlib import contextmanager
from datetime import UTC, datetime, timedelta
from pathlib import Path
from typing import Literal
from uuid import uuid4

import clickhouse_connect
import pytest
import yaml
from clickhouse_connect.driver.client import Client

DBT_EXECUTABLE = os.environ.get("DBT_EXECUTABLE") or str(Path(sys.executable).with_name("dbt"))
DBT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(DBT / "tests"))


HISTORY_START = datetime(1980, 1, 1, tzinfo=UTC)

COLUMNS = [
    "_airbyte_extracted_at",
    "insight_tenant_id",
    "insight_source_id",
    "project_key",
    "branch",
    "analysis_id",
    "unique_key",
    "record_type",
    "file_key",
    "line_number",
    "metadata",
]


@pytest.fixture(scope="module")
def profile(tmp_path_factory: pytest.TempPathFactory) -> Path:
    if os.getenv("TRANSFORM_TEST_DISPOSABLE") != "yes":
        pytest.skip("Requires a disposable ClickHouse warehouse")
    from disposable import prepare

    path = tmp_path_factory.mktemp("profile")
    prepare(("sonarqube",), path)
    return path


@pytest.fixture
def client(profile: Path) -> Iterator[Client]:
    with clickhouse_connect.get_client(
        host=os.environ["CLICKHOUSE_HOST"],
        port=int(os.environ["CLICKHOUSE_PORT"]),
        username=os.environ["CLICKHOUSE_USER"],
        password=os.environ["CLICKHOUSE_PASSWORD"],
    ) as connection:
        yield connection


def build(profile: Path, *flags: str) -> None:
    subprocess.run(
        [DBT_EXECUTABLE, "build", "--profiles-dir", str(profile), "--select", "tag:sonarqube", *flags],
        cwd=DBT,
        check=True,
        timeout=300,
    )


def seed(client: Client, tenant: str) -> None:
    stamp = datetime.now(UTC)
    history = []
    snapshots = []
    for branch in ("main", "feature", "missing", "short", "unmarked"):
        scope = [stamp, tenant, "source", "project", branch, "analysis"]
        prefix = f"{tenant}-{branch}"
        history.append([*scope, prefix, "analysis", "", None, '{"date":"2026-01-01T10:00:00+0200"}'])
        if branch == "missing":
            continue
        component = json.dumps({"qualifier": "FIL", "path": f"{branch}.py"})
        snapshots.append([*scope, prefix + "-file", "component", "file", None, component])
        for line, hits in enumerate((None, 0, 17), 1):
            data = {} if hits is None else {"lineHits": hits, "scmRevision": f"{branch}-{line}"}
            snapshots.append([*scope, f"{prefix}-{line}", "coverage", "file", line, json.dumps(data)])
        if branch != "unmarked":
            marker = json.dumps({"records": 5 if branch == "short" else 4})
            snapshots.append([*scope, prefix + "-done", "complete", "", None, marker])

    client.insert("bronze_sonarqube.project_data", history, column_names=COLUMNS)
    client.insert(
        "bronze_sonarqube.file_snapshots",
        snapshots + snapshots,
        column_names=COLUMNS,
        settings={"optimize_on_insert": 0},
    )
    raw = client.query(
        """
        SELECT count(), uniqExact(unique_key) FROM bronze_sonarqube.file_snapshots
        WHERE insight_tenant_id = {tenant:String}
        """,
        parameters={"tenant": tenant},
    )
    assert raw.result_rows == [(2 * len(snapshots), len(snapshots))]


def test_only_complete_snapshots_expose_files_and_lines_after_replay(client: Client, profile: Path) -> None:
    tenant = str(uuid4())
    seed(client, tenant)
    build(profile, "--full-refresh")
    params = {"tenant": tenant}
    analyses = client.query(
        """
        SELECT branch, snapshot_status FROM staging.sonarqube__analyses FINAL
        WHERE insight_tenant_id = {tenant:String} ORDER BY branch
        """,
        parameters=params,
    )
    assert analyses.result_rows == [
        ("feature", "complete"),
        ("main", "complete"),
        ("missing", "missing"),
        ("short", "incomplete"),
        ("unmarked", "incomplete"),
    ]
    files = client.query(
        """
        SELECT branch, file_path FROM staging.sonarqube__files FINAL
        WHERE insight_tenant_id = {tenant:String} ORDER BY branch
        """,
        parameters=params,
    )
    assert files.result_rows == [("feature", "feature.py"), ("main", "main.py")]
    lines = client.query(
        """
        SELECT branch, file_path, line_number, line_hits, scm_revision FROM staging.sonarqube__line_coverage FINAL
        WHERE insight_tenant_id = {tenant:String} ORDER BY branch, line_number
        """,
        parameters=params,
    )
    assert lines.result_rows == [
        ("feature", "feature.py", 1, None, None),
        ("feature", "feature.py", 2, 0, "feature-2"),
        ("feature", "feature.py", 3, 17, "feature-3"),
        ("main", "main.py", 1, None, None),
        ("main", "main.py", 2, 0, "main-2"),
        ("main", "main.py", 3, 17, "main-3"),
    ]


@contextmanager
def unmerged(client: Client) -> Iterator[None]:
    tables = ["bronze_sonarqube.file_snapshots", "bronze_sonarqube.project_data"]
    tables.extend(f"staging.sonarqube__{name}" for name in ("snapshots", "analyses", "files", "line_coverage"))
    try:
        for table in tables:
            client.command(f"SYSTEM STOP MERGES {table}")
        yield
    finally:
        for table in tables:
            client.command(f"SYSTEM START MERGES {table}")


def test_each_instance_advances_history_and_snapshots_independently(client: Client, profile: Path) -> None:
    tenant = str(uuid4())
    start = datetime(2026, 1, 1, tzinfo=UTC)
    date = "2026-01-01T10:00:00+0200"

    def emit(
        source: str, analysis: str, tick: int, kind: Literal["analysis", "complete", "incomplete"], hits: int = 0
    ) -> None:
        stamp = start + timedelta(seconds=tick)
        prefix = f"{tenant}-{source}-{analysis}"
        scope = [stamp, tenant, source, "project", "main", analysis]

        if kind == "analysis":
            rows = [[*scope, prefix, kind, "", None, json.dumps({"date": date}), "history"]]
            client.insert("bronze_sonarqube.project_data", rows, column_names=[*COLUMNS, "revision"])
            return

        if kind == "incomplete":
            rows = [[*scope, prefix + "-failed", kind, "", None, "{}", "failed"]]
        else:
            marker = json.dumps({"records": 4, "date": date})
            measure = json.dumps({"metric": "lines_to_cover", "value": "1"})
            component = json.dumps({"qualifier": "FIL", "path": "file.py"})
            line = json.dumps({"lineHits": hits})
            rows = [
                [*scope, prefix + "-project", "measure", "", None, measure, "snapshot"],
                [*scope, prefix + "-file", "component", "file", None, component, "snapshot"],
                [*scope, prefix + "-measure", "measure", "file", None, measure, "snapshot"],
                [*scope, prefix + "-line", "coverage", "file", 1, line, "snapshot"],
                [*scope, prefix + "-done", "complete", "", None, marker, "snapshot"],
            ]

        client.insert("bronze_sonarqube.file_snapshots", rows, column_names=[*COLUMNS, "revision"])

    def staged(model: str, columns: str, *, final: bool = True) -> list[tuple[object, ...]]:
        if model == "line_coverage" and final:
            return client.query(
                f"""
                SELECT f.insight_source_id, f.analysis_id, {columns}
                FROM staging.sonarqube__files AS f FINAL
                INNER JOIN staging.sonarqube__line_coverage AS l FINAL
                    USING (insight_tenant_id, insight_source_id, project_key, branch, file_key, content_hash)
                WHERE f.insight_tenant_id = {{tenant:String}}
                ORDER BY f.insight_source_id, f.analysis_id
                """,
                parameters={"tenant": tenant},
            ).result_rows
        result = client.query(
            f"""
            SELECT insight_source_id, analysis_id, {columns}
            FROM staging.sonarqube__{model} {"FINAL" if final else ""}
            WHERE insight_tenant_id = {{tenant:String}}
            ORDER BY insight_source_id, analysis_id
            """,
            parameters={"tenant": tenant},
        )
        return result.result_rows

    emit("a", "early", 100, "complete", 1)
    emit("a", "late", 101, "analysis")
    emit("a", "retry", 101, "analysis")
    emit("a", "retry", 102, "incomplete")
    emit("b", "early", 1, "analysis")
    emit("b", "early", 2, "complete", 2)
    build(profile, "--full-refresh")

    assert staged("analyses", "snapshot_status") == [
        ("a", "late", "missing"),
        ("a", "retry", "incomplete"),
        ("b", "early", "complete"),
    ]
    assert staged("files", "toHour(analysis_date), revision, reported_lines_to_cover") == [
        ("a", "early", 8, "snapshot", 1),
        ("b", "early", 8, "snapshot", 1),
    ]
    assert staged("line_coverage", "line_hits") == [("a", "early", 1), ("b", "early", 2)]

    with unmerged(client):
        emit("a", "early", 102, "analysis")
        emit("a", "late", 104, "complete", 3)
        emit("a", "retry", 105, "complete", 4)
        emit("b", "new", 3, "analysis")
        emit("b", "new", 4, "complete", 5)
        build(profile)

        keys = [("a", "early"), ("a", "late"), ("a", "retry"), ("b", "early"), ("b", "new")]
        expected = [(*key, "complete", 1) for key in keys]
        assert staged("analyses", "snapshot_status, reported_lines_to_cover") == expected
        assert staged("analyses", "toHour(analysis_date), revision") == [(*key, 8, "history") for key in keys]
        assert staged("line_coverage", "line_hits") == [
            (*key, hits) for key, hits in zip(keys, (1, 3, 4, 2, 5), strict=True)
        ]

        emit("a", "retry", 106, "incomplete")
        emit("b", "new", 5, "complete", 6)
        emit("b", "new", 6, "complete", 7)
        build(profile)

        assert staged("snapshots", "snapshot_status, reported_lines_to_cover") == expected
        assert staged("analyses", "snapshot_status, reported_lines_to_cover") == expected
        assert staged("files", "revision") == [(*key, "snapshot") for key in keys]
        assert staged("line_coverage", "line_hits") == [
            (*key, hits) for key, hits in zip(keys, (1, 3, 4, 2, 7), strict=True)
        ]
        assert staged("snapshots", "revision") == [(*key, "snapshot") for key in keys]

        build(profile)
        versions = {"snapshots": 8, "analyses": 9, "files": 6, "line_coverage": 6}
        for model, count in versions.items():
            assert len(staged(model, "unique_key", final=False)) == count, model

        earlier = (HISTORY_START - start) // timedelta(seconds=1)
        emit("new-source", "earlier", earlier, "complete", 8)
        build(profile)
        assert ("new-source", "earlier", 8) in staged("line_coverage", "line_hits")


def test_idle_run_prunes_old_granules_and_keeps_spill_limits(
    client: Client, profile: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    tenant = str(uuid4())
    lines = 65536
    client.command(
        """
        INSERT INTO bronze_sonarqube.file_snapshots
            (_airbyte_extracted_at, insight_tenant_id, insight_source_id, project_key, branch,
             analysis_id, unique_key, record_type, file_key, line_number, metadata)
        SELECT {stamp:DateTime64(3)}, {tenant:String}, 'demo','p','main','a',
            concat({tenant:String}, '-demo-[', toString(number), ']'),
            multiIf(number=0,'component',number>{lines:UInt64},'complete','coverage'),
            'f',number,
            multiIf(number=0,'{"qualifier":"FIL","path":"f"}',number>{lines:UInt64},
                concat('{"records":',toString({lines:UInt64}+1),'}'),'{}')
        FROM numbers({size:UInt64})
        """,
        parameters={"stamp": HISTORY_START, "tenant": tenant, "lines": lines, "size": lines + 2},
    )
    monkeypatch.setenv("DBT_QUERY_MEMORY_BYTES", "1000000000")
    build(profile, "--full-refresh")
    assert (
        client.command(
            "SELECT count() FROM staging.sonarqube__line_coverage FINAL WHERE insight_tenant_id={tenant:String}",
            parameters={"tenant": tenant},
        )
        == lines
    )
    start = client.command("SELECT toUnixTimestamp64Micro(now64(6))")
    build(profile)
    client.command("SYSTEM FLUSH LOGS")
    results = client.query(
        """
        SELECT extract(query, 'model.ingestion.sonarqube__([a-z_]+)') AS model,
               read_rows, query
        FROM system.query_log
        WHERE type='QueryFinish' AND query_kind='Insert'
          AND event_time_microseconds >= fromUnixTimestamp64Micro({start:Int64})
          AND query LIKE '%model.ingestion.sonarqube__%'
          AND query NOT ILIKE '%insert into `staging`.`sonarqube__attempts`%'
    """,
        parameters={"start": start},
    ).result_rows
    assert {row[0] for row in results} == {"snapshots", "analyses", "files", "line_coverage"}
    queue_reads = client.query(
        """
        SELECT read_rows, tables, columns, query FROM system.query_log
        WHERE type='QueryFinish' AND query_kind='Select'
          AND event_time_microseconds >= fromUnixTimestamp64Micro({start:Int64})
          AND query LIKE '%model.ingestion.sonarqube__%'
        """,
        parameters={"start": start},
    ).result_rows
    assert queue_reads
    discoveries = 0
    for read_rows, tables, columns, query in queue_reads:
        assert "staging.sonarqube__line_coverage" not in tables or read_rows == 0, query
        if "bronze_sonarqube.file_snapshots" in tables and read_rows >= lines:
            discoveries += 1
            assert "bronze_sonarqube.file_snapshots.metadata" not in columns, query
        else:
            assert read_rows < lines, query
    assert discoveries == 1
    for model, read_rows, sql in results:
        assert read_rows < lines, model
        for kind in ("group_by", "sort"):
            assert f"max_bytes_before_external_{kind}=500000000" in sql, model
    assert (
        client.command(
            "SELECT count() FROM system.data_skipping_indices WHERE database='bronze_sonarqube' AND table='file_snapshots' AND name='sq_extracted'"
        )
        == 1
    )


def test_sync_grants_allow_index_creation_and_repeated_builds(client: Client, profile: Path, tmp_path: Path) -> None:
    from dbt_profiles import Connection, build_profile

    user = "sonar_" + uuid4().hex
    password = uuid4().hex
    host = os.environ["CLICKHOUSE_HOST"]
    port = int(os.environ["CLICKHOUSE_PORT"])
    connection = Connection(host=host, port=port, user=user, password=password)
    (tmp_path / "profiles.yml").write_text(
        yaml.safe_dump(build_profile("local", connection, correlated_subqueries=True))
    )
    environment = os.environ | {
        "CLICKHOUSE_URL": f"http://{host}:{port}",
        "CLICKHOUSE_DATABASE": "insight",
        "CLICKHOUSE_SYNC_USER": user,
        "CLICKHOUSE_SYNC_PASSWORD": password,
        "CLICKHOUSE_SYNC_TOTAL_MEMORY_BYTES": "2000000000",
    }
    client.command("CREATE DATABASE IF NOT EXISTS dbt_test__audit")
    client.command("ALTER TABLE bronze_sonarqube.file_snapshots DROP INDEX IF EXISTS sq_extracted")
    try:
        subprocess.run(
            ["bash", str(DBT.parent / "scripts/bootstrap-db/provision-sync-access.sh")],
            check=True,
            env=environment,
            timeout=120,
        )
        for action in (["run", "--full-refresh"], ["run"], ["test"]):
            subprocess.run(
                [DBT_EXECUTABLE, *action, "--profiles-dir", str(tmp_path), "--select", "tag:sonarqube"],
                cwd=DBT,
                check=True,
                timeout=300,
            )
        ddl = client.command("SHOW CREATE TABLE bronze_sonarqube.file_snapshots")
        assert "INDEX sq_extracted " in ddl
        assert "PROJECTION sq_instances" not in ddl
        assert "deduplicate_merge_projection_mode" not in ddl
    finally:
        client.command(f"DROP USER IF EXISTS {user}")


def test_partial_line_insert_recovers_older_and_newest_analyses(client: Client, profile: Path) -> None:
    tenant = str(uuid4())
    start = datetime(2026, 1, 1, tzinfo=UTC)
    for i in range(3):
        prefix = f"{tenant}-demo-{i}"
        scope = [start + timedelta(seconds=i), tenant, "demo", "p", "main", str(i)]
        rows = [[*scope, prefix + "f", "component", "f", None, '{"qualifier":"FIL","path":"f"}']]
        for line in (1, 2, 3):
            rows.append([*scope, prefix + str(line), "coverage", "f", line, json.dumps({"lineHits": i})])
        rows.append(
            [
                start + timedelta(seconds=i, milliseconds=500),
                *scope[1:],
                prefix + "done",
                "complete",
                "",
                None,
                '{"records":4}',
            ]
        )
        client.insert("bronze_sonarqube.file_snapshots", rows, column_names=COLUMNS)
    build(profile, "--full-refresh")
    params = {"tenant": tenant}

    def counts() -> list[tuple[object, ...]]:
        return client.query(
            """
            SELECT analysis_id,count()
            FROM staging.sonarqube__line_coverage FINAL
            WHERE insight_tenant_id={tenant:String}
            GROUP BY analysis_id ORDER BY analysis_id
            """,
            parameters=params,
        ).result_rows

    client.command(
        """
        ALTER TABLE staging.sonarqube__line_coverage DELETE
        WHERE insight_tenant_id={tenant:String} AND analysis_id!='1' AND line_number>1
        SETTINGS mutations_sync=1
        """,
        parameters=params,
    )
    with unmerged(client):
        assert counts() == [("0", 1), ("1", 3), ("2", 1)]
        build(profile)
        assert counts() == [("0", 3), ("1", 3), ("2", 3)]
        build(profile)
        assert (
            client.command(
                """
            SELECT count() FROM staging.sonarqube__line_coverage FINAL
            WHERE insight_tenant_id={tenant:String}
        """,
                parameters=params,
            )
            == 9
        )


def insert_snapshots(client: Client, tenant: str, size: int) -> None:
    start = datetime(2026, 1, 1, tzinfo=UTC)
    rows = []
    history = []
    for i in range(size):
        prefix = f"{tenant}-demo-[{i}]"
        scope = [tenant, "demo", "p", "main", str(i)]
        history.append([start, *scope, prefix, "analysis", "", None, "{}"])
        for file in ("f", "g"):
            key = prefix + file
            rows.append([start, *scope, key, "component", file, None, '{"qualifier":"FIL","path":"f"}'])
            rows.append([start, *scope, key + "1", "coverage", file, 1, json.dumps({"lineHits": i})])
        rows.append([start + timedelta(seconds=1), *scope, prefix + "done", "complete", "", None, '{"records":4}'])
    client.insert("bronze_sonarqube.file_snapshots", rows, column_names=COLUMNS)
    client.insert("bronze_sonarqube.project_data", history, column_names=COLUMNS)


def test_each_staging_grain_has_one_row_after_replay(client: Client, profile: Path) -> None:
    tenant = str(uuid4())
    seed(client, tenant)
    insert_snapshots(client, tenant, 2)
    build(profile, "--full-refresh")

    analysis = "insight_tenant_id, insight_source_id, project_key, branch, analysis_id"
    grains = {
        "snapshots": analysis,
        "analyses": analysis,
        "files": f"{analysis}, file_key",
        "line_coverage": "insight_tenant_id, insight_source_id, project_key, branch, file_key, content_hash, line_number",
    }
    largest_groups = {}
    for model, grain in grains.items():
        largest_groups[model] = client.command(
            f"""
            SELECT max(rows_per_grain) FROM (
                SELECT count() AS rows_per_grain
                FROM staging.sonarqube__{model} FINAL
                WHERE insight_tenant_id = {{tenant:String}}
                GROUP BY {grain}
            )
            """,
            parameters={"tenant": tenant},
        )

    assert largest_groups == dict.fromkeys(grains, 1)


def test_batches_keep_interleaved_analyses_whole_and_drain_tied_timestamps(client: Client, profile: Path) -> None:
    tenant = str(uuid4())
    build(profile, "--full-refresh")
    insert_snapshots(client, tenant, 41)

    def count(model: str) -> int:
        return client.command(
            f"SELECT count() FROM staging.sonarqube__{model} FINAL WHERE insight_tenant_id={{tenant:String}}",
            parameters={"tenant": tenant},
        )

    subprocess.run(
        [DBT_EXECUTABLE, "run", "--profiles-dir", str(profile), "--select", "sonarqube__snapshots"],
        cwd=DBT,
        check=True,
        timeout=300,
    )
    assert count("snapshots") == 41
    build(profile)
    assert count("snapshots") == count("analyses") == 41
    assert count("files") == count("line_coverage") == 82
    build(profile)
    assert count("files") == count("line_coverage") == 82


def test_lost_files_recover_or_stop_and_report_the_analysis(client: Client, profile: Path) -> None:
    tenant = str(uuid4())
    params = {"tenant": tenant}
    insert_snapshots(client, tenant, 3)
    build(profile, "--full-refresh")
    for table in ("staging.sonarqube__files", "staging.sonarqube__line_coverage", "bronze_sonarqube.file_snapshots"):
        condition = "analysis_id != '0' AND" if table.startswith("bronze") else ""
        client.command(
            f"""
            ALTER TABLE {table} DELETE WHERE insight_tenant_id={{tenant:String}}
                AND {condition} (file_key='g' OR analysis_id='2')
            SETTINGS mutations_sync=1
            """,
            parameters=params,
        )
    for _ in range(4):
        build(profile)
    for model in ("files", "line_coverage"):
        assert client.query(
            f"""
            SELECT analysis_id, count() FROM staging.sonarqube__{model} FINAL
            WHERE insight_tenant_id={{tenant:String}} GROUP BY analysis_id ORDER BY analysis_id
            """,
            parameters=params,
        ).result_rows == [("0", 2), ("1", 1)]
    assert client.query(
        """
        SELECT insight_source_id, attempts, count() FROM staging.sonarqube__attempts FINAL
        WHERE insight_tenant_id = {tenant:String} AND model_name IN ('sonarqube__files', 'sonarqube__line_coverage')
        GROUP BY insight_source_id, attempts ORDER BY attempts
        """,
        parameters=params,
    ).result_rows == [("demo", 0, 2), ("demo", 3, 4)]
    audit = "assert_sonarqube_complete_snapshot_counts"
    database = client.command("SELECT database FROM system.tables WHERE name={name:String}", parameters={"name": audit})
    assert client.query(
        f"""
        SELECT project_key, branch, analysis_id, record_kind, actual_records, expected_records
        FROM `{database}`.{audit} WHERE insight_tenant_id={{tenant:String}} ORDER BY analysis_id, record_kind
        """,
        parameters=params,
    ).result_rows == [
        ("p", "main", "1", "file", 1, 2),
        ("p", "main", "1", "line", 1, 2),
        ("p", "main", "2", "file", 0, 2),
        ("p", "main", "2", "line", 0, 2),
    ]


@pytest.mark.parametrize("delay_ms", [0, 1000])
def test_late_marker_reunites_previously_staged_data(client: Client, profile: Path, delay_ms: int) -> None:
    tenant = str(uuid4())
    start = datetime(2026, 1, 1, tzinfo=UTC)
    scope = [tenant, "demo", "p", "main", "split"]
    analysis = [start, *scope, tenant + "-analysis", "analysis", "", None, '{"date":"2026-01-01T00:00:00Z"}']
    client.insert("bronze_sonarqube.project_data", [analysis], column_names=COLUMNS)
    last = start + timedelta(seconds=1)
    rows = [
        [start, *scope, tenant + "-file", "component", "f", None, '{"qualifier":"FIL","path":"f"}'],
        [last, *scope, tenant + "-line", "coverage", "f", 1, '{"lineHits":1}'],
    ]
    client.insert("bronze_sonarqube.file_snapshots", rows, column_names=COLUMNS)
    build(profile, "--full-refresh")
    params = {"tenant": tenant}
    status = "SELECT snapshot_status, actual_records FROM staging.sonarqube__snapshots FINAL WHERE insight_tenant_id={tenant:String}"
    assert client.query(status, parameters=params).result_rows == [("incomplete", 2)]
    marker = [last + timedelta(milliseconds=delay_ms), *scope, tenant + "-done", "complete", "", None, '{"records":2}']
    client.insert("bronze_sonarqube.file_snapshots", [marker], column_names=COLUMNS)
    build(profile)
    assert client.query(status, parameters=params).result_rows == [("complete", 2)]
    assert (
        client.command(
            "SELECT snapshot_status FROM staging.sonarqube__analyses FINAL WHERE insight_tenant_id={tenant:String}",
            parameters=params,
        )
        == "complete"
    )
    for model in ("files", "line_coverage"):
        assert (
            client.command(
                f"SELECT count() FROM staging.sonarqube__{model} FINAL WHERE insight_tenant_id={{tenant:String}}",
                parameters=params,
            )
            == 1
        )


def test_invalid_batch_identities_reach_the_dbt_checks(client: Client, profile: Path) -> None:
    build(profile, "--full-refresh")
    stamp = datetime.now(UTC)
    prefix = uuid4().hex
    rows = []
    for i, (tenant, source) in enumerate(((None, prefix), ("", prefix), (str(uuid4()), None), (str(uuid4()), ""))):
        scope = [stamp, tenant, source, prefix, "main", str(i)]
        rows.append([*scope, f"{prefix}-{i}", "complete", "", None, '{"records":0}'])
    client.insert("bronze_sonarqube.file_snapshots", rows, column_names=COLUMNS)
    args = [
        "--profiles-dir",
        str(profile),
        "--select",
        "sonarqube__snapshots",
        "--vars",
        "bronze_tenant_on_invalid: warn",
    ]
    subprocess.run([DBT_EXECUTABLE, "run", *args], cwd=DBT, check=True, timeout=300)
    assert client.query(
        """
        SELECT analysis_id FROM staging.sonarqube__snapshots FINAL
        WHERE project_key={prefix:String} AND (insight_tenant_id='' OR insight_source_id='') ORDER BY analysis_id
        """,
        parameters={"prefix": prefix},
    ).result_rows == [("0",), ("1",), ("2",), ("3",)]
    result = subprocess.run(
        [DBT_EXECUTABLE, "test", *args], cwd=DBT, capture_output=True, text=True, check=False, timeout=300
    )
    for field in ("insight_tenant_id", "insight_source_id"):
        assert f"FAIL 2 not_empty_sonarqube__snapshots_{field}" in result.stdout, result.stdout
    assert result.returncode == 1
