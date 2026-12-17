import json
import os
import subprocess
import sys
from datetime import UTC, datetime
from pathlib import Path
from uuid import uuid4

import clickhouse_connect
import pytest
from clickhouse_connect.driver.client import Client

DBT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(DBT / "tests"))


def seed(client: Client, tenant: str) -> None:
    columns = [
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

    client.insert("bronze_sonarqube.project_data", history, column_names=columns)
    client.insert(
        "bronze_sonarqube.file_snapshots",
        snapshots + snapshots,
        column_names=columns,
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


def test_only_complete_snapshots_expose_files_and_lines_after_replay(tmp_path: Path) -> None:
    if os.getenv("TRANSFORM_TEST_DISPOSABLE") != "yes":
        pytest.skip("Requires a disposable ClickHouse warehouse")
    from disposable import prepare

    prepare(("sonarqube",), tmp_path)
    tenant = str(uuid4())
    with clickhouse_connect.get_client(
        host=os.environ["CLICKHOUSE_HOST"],
        port=int(os.environ["CLICKHOUSE_PORT"]),
        username=os.environ["CLICKHOUSE_USER"],
        password=os.environ["CLICKHOUSE_PASSWORD"],
    ) as client:
        seed(client, tenant)
        subprocess.run(
            [os.environ["DBT_EXECUTABLE"], "run", "--profiles-dir", str(tmp_path), "--select", "tag:sonarqube"],
            cwd=DBT,
            check=True,
        )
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
            SELECT branch, file_path, line_number, line_hits, scm_revision FROM staging.sonarqube__line_coverage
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
