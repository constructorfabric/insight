import json
from datetime import UTC, datetime, timedelta
from uuid import uuid4

from clickhouse_connect.driver.client import Client
from dbt.cli.main import dbtRunner
from two_tenants import DBT, OTHER_TENANT, SOURCE, TENANT, TENANTS, Warehouse

START = datetime(2026, 1, 1, tzinfo=UTC)
SELECTOR = "tag:sonarqube+"
SILVER = "tag:silver,tag:sonarqube+"
MODELS = (
    "class_quality_analyses",
    "class_quality_files",
    "class_quality_line_coverage",
    "mtr_quality_project_coverage",
    "mtr_quality_file_coverage",
)

Measures = tuple[int, int, str | None]


def seed(
    client: Client,
    tenant: str,
    source: str,
    analysis: str,
    project: Measures | None = None,
    files: list[tuple[list[int | None], Measures | None]] | None = None,
    stamp: datetime = START,
) -> None:
    project_key, branch = "project", "main"
    scope = [tenant, source, project_key, branch, analysis]

    def record(kind: str, data: dict[str, object], file: str = "", line: int | None = None) -> list[object]:
        ids: list[object] = [project_key, branch, "", analysis, kind, file, line]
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
    analysis_row = record("analysis", {"date": stamp.isoformat()})
    client.insert("bronze_sonarqube.project_data", [analysis_row], column_names=columns)
    if files is None:
        return

    rows: list[list[object]] = []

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
        rows.append(record("complete", {"records": len(rows) + int(analysis == "short"), "date": stamp.isoformat()}))
    client.insert("bronze_sonarqube.file_snapshots", rows + rows, column_names=columns)


def test_complete_snapshots_preserve_source_measures_and_distinguish_zero_from_missing(case: Warehouse) -> None:
    client = case.client
    tenant = TENANT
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
    case.build(SELECTOR)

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


def test_each_tenant_reads_its_own_coverage_with_the_same_source_and_analysis_ids(case: Warehouse) -> None:
    seed(case.client, TENANT, SOURCE, "initial")
    case.build(SELECTOR)
    for i in range(39):
        seed(case.client, OTHER_TENANT, SOURCE, f"before-{i}", files=[([1], None)])

    labels = {TENANT: 7, OTHER_TENANT: 3}
    for tenant, value in labels.items():
        measures = (value, 1, "50")
        hits = [value, value] if tenant == TENANT else [value]
        seed(case.client, tenant, SOURCE, "shared", measures, [(hits, measures)])

    case.build("tag:sonarqube", full_refresh=True)
    lines = "silver.class_quality_line_coverage"
    assert case.client.command("SELECT uniqExact(_version) FROM staging.sonarqube__line_coverage") == 1
    case.build(SILVER)
    assert case.client.query(f"SELECT insight_tenant_id FROM {lines} FINAL WHERE analysis_id='shared'").result_rows == [
        (OTHER_TENANT,)
    ]

    case.build(SILVER)
    for model in MODELS:
        field = "line_hits" if model == "class_quality_line_coverage" else "reported_lines_to_cover"
        actual = case.by_tenant(
            f"SELECT insight_tenant_id, insight_source_id, {field} AS value FROM silver.{model} FINAL "
            "WHERE analysis_id='shared'"
        )
        expected = {}
        for tenant in TENANTS:
            size = 2 if model == "class_quality_line_coverage" and tenant == TENANT else 1
            expected[tenant] = [{"insight_source_id": SOURCE, "value": labels[tenant]}] * size
        assert actual == expected, model

    last_copy = f"SELECT max(_copied_at) FROM {lines} WHERE analysis_id='shared'"
    before = case.client.command(last_copy)
    case.build(SILVER)
    assert case.client.command(last_copy) == before


def test_a_late_marker_at_the_same_time_completes_an_older_analysis(case: Warehouse) -> None:
    client = case.client
    seed(client, TENANT, SOURCE, "late", (2, 0, "100"), [([1], None)])
    seed(client, TENANT, SOURCE, "new", stamp=START + timedelta(days=1))
    marker = "bronze_sonarqube.file_snapshots"
    client.command(f"ALTER TABLE {marker} DELETE WHERE record_type='complete' SETTINGS mutations_sync=1")
    case.build(SELECTOR)
    query = (
        "SELECT snapshot_status, lines_to_cover FROM silver.mtr_quality_project_coverage FINAL WHERE analysis_id='late'"
    )
    assert client.query(query).result_rows == [("incomplete", None)]
    case.insert(
        marker,
        TENANT,
        {
            "unique_key": f'{TENANT}-{SOURCE}-["project","main","","late","complete","",null]',
            "project_key": "project",
            "analysis_id": "late",
            "branch": "main",
            "record_type": "complete",
            "metadata": '{"records":5}',
        },
        extracted=START.isoformat(),
    )
    case.build(SELECTOR)
    assert client.query(query).result_rows == [("complete", 2)]


def test_silver_repairs_short_inserts_without_rewriting_complete_analyses(case: Warehouse) -> None:
    client = case.client
    for i in range(2):
        seed(client, TENANT, SOURCE, str(i), files=[([1, 2], None), ([3], None)], stamp=START + timedelta(days=i))
    case.build(SELECTOR)
    for model in MODELS:
        where = "analysis_id='0'"
        if "file" in model or "line" in model:
            where += " AND file_key='file-1'"
        client.command(f"ALTER TABLE silver.{model} DELETE WHERE {where} SETTINGS mutations_sync=1")

    def copies() -> dict[str, object]:
        return {
            model: client.command(f"SELECT max(_copied_at) FROM silver.{model} FINAL WHERE analysis_id='1'")
            for model in MODELS
        }

    before = copies()
    case.build(SELECTOR)
    assert before == copies()
    expected = {
        "class_quality_analyses": 1,
        "class_quality_files": 2,
        "class_quality_line_coverage": 3,
        "mtr_quality_project_coverage": 1,
        "mtr_quality_file_coverage": 2,
    }
    for model, count in expected.items():
        assert client.command(f"SELECT count() FROM silver.{model} FINAL WHERE analysis_id='0'") == count, model


def test_silver_drains_tied_versions_in_batches_of_whole_analyses(case: Warehouse) -> None:
    seed(case.client, TENANT, SOURCE, "initial", files=[([1], None)])
    case.build(SELECTOR)
    for i in range(41):
        seed(case.client, TENANT, SOURCE, str(i), files=[([1, 2], None)], stamp=START + timedelta(days=1))
    case.build("tag:sonarqube")
    case.build("tag:sonarqube")

    for expected in (40, 41):
        case.build(SILVER)
        for model in MODELS:
            actual = case.client.query(
                f"SELECT uniqExact(analysis_id), count() FROM silver.{model} FINAL WHERE analysis_id!='initial'"
            ).result_rows
            rows = 2 if model == "class_quality_line_coverage" else 1
            size = 41 if model in ("class_quality_analyses", "mtr_quality_project_coverage") else expected
            assert actual == [(size, size * rows)], model


def test_upgrade_materializes_each_staging_projection_in_a_separate_statement(case: Warehouse) -> None:
    seed(case.client, TENANT, SOURCE, "prior", files=[([1], None)])
    case.build("tag:sonarqube")
    tables = ("sonarqube__analyses", "sonarqube__files", "sonarqube__line_coverage")
    for table in tables:
        case.client.command(f"ALTER TABLE staging.{table} DROP PROJECTION sq_ranges")
    case.client.command("ALTER TABLE staging.sonarqube__analyses RESET SETTING deduplicate_merge_projection_mode")

    start = case.client.command("SELECT toUnixTimestamp64Micro(now64(6))")
    case.build(SELECTOR)
    case.client.command("SYSTEM FLUSH LOGS")
    changes = case.client.query(
        """
        SELECT query FROM system.query_log
        WHERE type = 'QueryFinish' AND query_kind = 'Alter'
          AND event_time_microseconds >= fromUnixTimestamp64Micro({start:Int64})
          AND query LIKE '%PROJECTION%sq_ranges%'
        """,
        parameters={"start": start},
    ).result_rows
    for table in tables:
        statements = [sql for (sql,) in changes if table in sql]
        assert any("ADD PROJECTION" in sql and "MATERIALIZE" not in sql for sql in statements), table
        assert any("MATERIALIZE PROJECTION" in sql for sql in statements), table
        assert case.client.command(
            "SELECT count() FROM system.projection_parts WHERE database='staging' AND table={table:String}"
            " AND name='sq_ranges' AND active",
            parameters={"table": table},
        ), table
    for model in MODELS:
        assert case.client.command(f"SELECT count() FROM silver.{model} FINAL") == 1, model


def test_silver_reports_only_exhausted_copies_and_admits_later_analyses(case: Warehouse) -> None:
    seed(case.client, TENANT, SOURCE, "stuck", files=[([1], None)])
    case.build(SELECTOR)
    target = "class_quality_line_coverage"
    audit = "assert_sonarqube_silver_copies"

    def findings() -> list[tuple[object, ...]]:
        result = dbtRunner().invoke(
            ["test", "--project-dir", str(DBT), "--profiles-dir", str(case.profile), "--select", audit, "--quiet"]
        )
        assert result.success, result.exception
        return case.client.query(
            f"SELECT insight_tenant_id, model_name, analysis_id, expected, actual FROM dbt_test__audit.{audit}"
        ).result_rows

    for attempt in range(3):
        case.client.command(f"TRUNCATE TABLE silver.{target}")
        if attempt == 1:
            assert findings() == []
        case.build(target)
        assert case.client.command(f"SELECT count() FROM silver.{target} FINAL") == 1, attempt

    case.client.command(f"TRUNCATE TABLE silver.{target}")
    seed(case.client, TENANT, SOURCE, "later", files=[([2], None)], stamp=START + timedelta(days=1))
    case.build(SELECTOR)
    assert case.client.query(f"SELECT analysis_id FROM silver.{target} FINAL").result_rows == [("later",)]
    assert findings() == [(TENANT, target, "stuck", 1, 0)]
