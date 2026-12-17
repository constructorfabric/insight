import json
import os
import sys
from datetime import UTC, datetime
from pathlib import Path
from uuid import uuid4

import clickhouse_connect
import pytest
import yaml
from clickhouse_connect.driver.client import Client
from dbt.cli.main import dbtRunner

DBT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(DBT / "tests"))
sys.path.insert(0, str(DBT.parent / "scripts"))

Measures = tuple[int, int, str | None]


def seed(
    client: Client,
    tenant: str,
    source: str,
    analysis: str,
    project: Measures | None = None,
    files: list[tuple[list[int | None], Measures | None]] | None = None,
) -> None:
    project_key, branch = "project", "main"
    scope = [tenant, source, project_key, branch, analysis]
    stamp = datetime.now(UTC)

    def record(kind: str, data: dict, file: str = "", line: int | None = None) -> list:
        ids = [project_key, branch, "", analysis, kind, file, line]
        if "metric" in data:
            ids.append(data["metric"])
        key = f"{tenant}-{source}-" + json.dumps(ids, ensure_ascii=False, separators=(",", ":"))
        return [str(uuid4()), stamp, "{}", 0, *scope, "same-revision", key, kind, file, line, json.dumps(data)]

    columns = [
        "_airbyte_raw_id",
        "_airbyte_extracted_at",
        "_airbyte_meta",
        "_airbyte_generation_id",
        "insight_tenant_id",
        "insight_source_id",
        "project_key",
        "branch",
        "analysis_id",
        "revision",
        "unique_key",
        "record_type",
        "file_key",
        "line_number",
        "metadata",
    ]
    history = record("analysis", {"date": "2026-01-01T10:00:00+0200"})
    client.insert("bronze_sonarqube.project_data", [history], column_names=columns)
    if files is None:
        return

    rows = []

    def measures(file: str, total: int, missed: int, percent: str | None) -> None:
        for metric, value in (("lines_to_cover", total), ("uncovered_lines", missed), ("line_coverage", percent)):
            if value is not None:
                rows.append(record("measure", {"metric": metric, "value": str(value)}, file))

    if project is not None:
        measures("", *project)
    for index, (counts, file_measures) in enumerate(files):
        file = f"file-{index}"
        rows.append(record("component", {"qualifier": "FIL", "path": f"{file}.py"}, file))
        if file_measures is not None:
            measures(file, *file_measures)
        for number, count in enumerate(counts, 1):
            values = {} if count is None else {"lineHits": count}
            rows.append(record("coverage", values, file, number))
    if analysis != "unmarked":
        rows.append(record("complete", {"records": len(rows) + int(analysis == "short")}))
    client.insert("bronze_sonarqube.file_snapshots", rows + rows, column_names=columns)


def test_line_coverage(tmp_path: Path) -> None:
    if os.getenv("SONARQUBE_TEST_DISPOSABLE") != "yes":
        pytest.skip("Requires a disposable ClickHouse warehouse")
    from bronze import create_bronze
    from dbt_profiles import Connection, build_profile

    connection = Connection(
        host=os.environ["CLICKHOUSE_HOST"],
        port=int(os.environ["CLICKHOUSE_HTTP_PORT"]),
        user=os.environ["CLICKHOUSE_USER"],
        password=os.environ["CLICKHOUSE_PASSWORD"],
        schema="default",
    )
    client = clickhouse_connect.get_client(
        host=connection.host, port=connection.port, username=connection.user, password=connection.password
    )
    create_bronze(
        "sonarqube", port=connection.port, user=connection.user, password=connection.password, database="default"
    )
    for database in ("staging", "silver", "identity", "config"):
        client.command(f"CREATE DATABASE IF NOT EXISTS {database}")
    tenant = str(uuid4())
    seed(
        client,
        tenant,
        "a",
        "native",
        project=(9, 2, "77.8"),
        files=[([2, 0, None, 1], (3, 2, "33.3")), ([1], (1, 0, None)), ([None], (1, 2, None))],
    )
    seed(client, tenant, "a", "missing")
    for analysis in ("short", "unmarked"):
        seed(client, tenant, "a", analysis, project=(1, 0, "100"), files=[([1], (1, 0, "100"))])
    seed(client, tenant, "a", "empty", files=[([None], None)])
    seed(client, tenant, "a", "no-lines", project=(0, 0, None), files=[([], (0, 0, None))])
    seed(client, tenant, "b", "native", project=(1, 1, "0.0"), files=[([0], (1, 1, "0.0"))])
    seed(client, str(uuid4()), "a", "native", project=(1, 0, "100"), files=[([1], (1, 0, "100"))])

    profile = build_profile("test", connection, correlated_subqueries=False)
    (tmp_path / "profiles.yml").write_text(yaml.safe_dump(profile))
    result = dbtRunner().invoke(
        ["run", "--project-dir", str(DBT), "--profiles-dir", str(tmp_path), "--select", "tag:sonarqube+"]
    )
    assert result.success, result.exception

    tables = client.query(
        """
        SELECT name, engine, sorting_key, partition_key
        FROM system.tables
        WHERE (database = 'staging' AND name IN ('sonarqube__analyses', 'sonarqube__files'))
           OR (database = 'silver' AND name IN (
               'class_quality_analyses', 'class_quality_files', 'class_quality_line_coverage',
               'mtr_quality_project_coverage', 'mtr_quality_file_coverage'
           ))
        """
    )
    assert len(tables.result_rows) == 7
    for name, engine, sorting_key, partition_key in tables.result_rows:
        assert (engine, sorting_key, partition_key) == ("ReplacingMergeTree", "unique_key", ""), name

    params = {"tenant": tenant}
    projects = client.query(
        """
        SELECT insight_source_id, analysis_id, snapshot_status, lines_to_cover, covered_lines,
               uncovered_lines, line_coverage_pct, reported_line_coverage_pct
        FROM silver.mtr_quality_project_coverage FINAL
        WHERE insight_tenant_id = {tenant:String}
        ORDER BY insight_source_id, analysis_id
        """,
        parameters=params,
    )
    assert projects.result_rows == [
        ("a", "empty", "complete", None, None, None, None, None),
        ("a", "missing", "missing", None, None, None, None, None),
        ("a", "native", "complete", 9, 7, 2, 77.8, 77.8),
        ("a", "no-lines", "complete", 0, 0, 0, None, None),
        ("a", "short", "incomplete", None, None, None, None, None),
        ("a", "unmarked", "incomplete", None, None, None, None, None),
        ("b", "native", "complete", 1, 0, 1, 0.0, 0.0),
    ]
    files = client.query(
        """
        SELECT insight_source_id, analysis_id, file_path, lines_to_cover, covered_lines, uncovered_lines, line_coverage_pct
        FROM silver.mtr_quality_file_coverage FINAL
        WHERE insight_tenant_id = {tenant:String}
        ORDER BY insight_source_id, analysis_id, file_path
        """,
        parameters=params,
    )
    assert files.result_rows == [
        ("a", "empty", "file-0.py", None, None, None, None),
        ("a", "native", "file-0.py", 3, 1, 2, 33.3),
        ("a", "native", "file-1.py", 1, 1, 0, None),
        ("a", "native", "file-2.py", 1, None, 2, None),
        ("a", "no-lines", "file-0.py", 0, 0, 0, None),
        ("b", "native", "file-0.py", 1, 0, 1, 0.0),
    ]
    lines = client.query(
        """
        SELECT file_path, line_number, line_hits
        FROM silver.class_quality_line_coverage FINAL
        WHERE insight_tenant_id = {tenant:String} AND insight_source_id = 'a' AND analysis_id != 'empty'
        ORDER BY file_path, line_number
        """,
        parameters=params,
    )
    assert lines.result_rows == [
        ("file-0.py", 1, 2),
        ("file-0.py", 2, 0),
        ("file-0.py", 3, None),
        ("file-0.py", 4, 1),
        ("file-1.py", 1, 1),
        ("file-2.py", 1, None),
    ]
    client.close()
