from collections.abc import Iterator, Sequence
from contextlib import ExitStack, contextmanager
from datetime import UTC, datetime, timedelta
from functools import partial

import pytest
from dbt.adapters.clickhouse.connections import ClickHouseConnectionManager
from test_line_coverage import SELECTOR, START, seed
from test_sonarqube_drain import (
    ATTEMPTS,
    BRONZE,
    LAYERS,
    SILVER,
    SILVER_CHECK,
    STAGED,
    STAGING_CHECK,
    add,
    assert_storage,
    audit,
    bronze,
    read,
    stop_insert,
)
from two_tenants import SOURCE, TENANT, Warehouse

SNAPSHOTS = "staging.sonarqube__snapshots"


def take(case: Warehouse, where: str) -> tuple[Sequence[str], list[list[object]]]:
    found = case.client.query(f"SELECT * FROM {BRONZE} FINAL WHERE {where}")
    case.client.command(f"ALTER TABLE {BRONZE} DELETE WHERE {where} SETTINGS mutations_sync=1")
    rows = [[v.replace(tzinfo=UTC) if isinstance(v, datetime) else v for v in row] for row in found.result_rows]
    assert rows, where
    return found.column_names, rows


def restore(case: Warehouse, columns: Sequence[str], rows: Sequence[Sequence[object]]) -> None:
    case.client.insert(BRONZE, rows, column_names=list(columns))


@contextmanager
def assert_no_rows_inserted(case: Warehouse) -> Iterator[None]:
    start = case.client.command("SELECT toUnixTimestamp64Micro(now64(6))")
    yield
    case.client.command("SYSTEM FLUSH LOGS")
    inserts = case.client.query(
        """
        SELECT written_rows, query FROM system.query_log
        WHERE type='QueryFinish' AND query_kind='Insert'
          AND event_time_microseconds >= fromUnixTimestamp64Micro({start:Int64})
          AND (query ILIKE '%sonarqube__%' OR query ILIKE '%quality_file%' OR query ILIKE '%quality_line%')
        """,
        parameters={"start": start},
    ).result_rows
    assert inserts
    for written_rows, query in inserts:
        assert written_rows == 0, query


def test_incomplete_reads_wait_without_repeating_and_load_after_their_last_record(case: Warehouse) -> None:
    rereads = ("marker-later", "marker-same-time", "second-line")
    for i, analysis in enumerate(rereads):
        seed(case.client, TENANT, SOURCE, analysis, project=(1, 0, "100"), files=[([i], None), ([i], None)])
    case.build(SELECTOR)
    assert_storage(case, 6)
    previous = read(case)

    for i, analysis in enumerate((*rereads, "first-line", "short", "unmarked"), 10):
        add(case, analysis, 1, [i, i])
    second_read = f"_airbyte_extracted_at=toDateTime64({(START + timedelta(days=1)).timestamp()}, 3)"
    markers, later = take(case, "record_type='complete' AND analysis_id='marker-later'")
    for row in later:
        row[markers.index("_airbyte_extracted_at")] = START + timedelta(days=1, seconds=1)
    waiting = [
        (markers, later),
        take(case, "record_type='complete' AND analysis_id='marker-same-time'"),
        take(case, f"record_type='coverage' AND analysis_id IN ('first-line', 'second-line') AND {second_read}"),
    ]
    case.build(SELECTOR)
    assert read(case) == previous

    query = f"SELECT analysis_id, run_id FROM {ATTEMPTS} FINAL WHERE model_name='sonarqube__snapshots' ORDER BY ALL"
    runs = case.client.query(query).result_rows
    assert len({run for _, run in runs}) == 1 and len(runs) == 6
    with assert_no_rows_inserted(case):
        case.build(SELECTOR)
    assert case.client.query(query).result_rows == runs

    for columns, rows in waiting:
        restore(case, columns, rows)
    add(case, "unmarked", 1, [15, 15, 15])
    case.build(SELECTOR)
    complete = [row for row in bronze(case) if row[1] not in ("short", "unmarked")]
    for layer in LAYERS:
        assert read(case, layer) == complete, layer
        assert case.client.command(f"SELECT count() FROM {layer}line_coverage") == 14, layer
    assert case.client.query(
        f"""
        SELECT s.analysis_id, s.snapshot_status, s.actual_records, s.read_signature = a.input_version
        FROM {SNAPSHOTS} AS s FINAL
        INNER JOIN {ATTEMPTS} AS a FINAL USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
        WHERE a.model_name='sonarqube__snapshots'
        ORDER BY s.analysis_id
        """
    ).result_rows == [
        ("first-line", "complete", 4, 1),
        ("marker-later", "complete", 4, 1),
        ("marker-same-time", "complete", 4, 1),
        ("second-line", "complete", 4, 1),
        ("short", "incomplete", 4, 1),
        ("unmarked", "incomplete", 6, 1),
    ]
    assert case.client.command(f"SELECT sum(attempts) FROM {ATTEMPTS} FINAL") == 0

    with assert_no_rows_inserted(case):
        case.build(SELECTOR)


def test_a_sync_loads_only_the_versions_that_it_selected(case: Warehouse) -> None:
    add(case, "a", 0, [1])
    case.build(SELECTOR)
    previous = read(case)
    add(case, "a", 1, [2])
    with stop_insert(SNAPSHOTS, "after", event=lambda: add(case, "a", 2, [3])):
        case.build("+sonarqube__snapshots")
    assert case.client.command(f"SELECT sum(attempts) FROM {ATTEMPTS} FINAL") == 0

    files = "staging.sonarqube__files"
    analyses = {"silver.class_quality_analyses": "staging.sonarqube__analyses"}
    steps = (
        {STAGED: files, **analyses},
        {SILVER: files, **analyses},
        {"silver.class_quality_files": files, **analyses},
        {
            "silver.mtr_quality_file_coverage": "silver.class_quality_files",
            "silver.mtr_quality_project_coverage": "silver.class_quality_analyses",
        },
    )
    for feeders in steps:
        assert read(case) == previous
        with ExitStack() as stack:
            for target, feeder in feeders.items():
                change = ", 'unchecked' AS content_hash" if target == "silver.class_quality_files" else ""
                newer = f"INSERT INTO {feeder} SELECT * REPLACE (_version + 1 AS _version{change}) FROM {feeder} FINAL"
                stack.enter_context(stop_insert(target, "before", event=partial(case.client.command, newer)))
            case.build(SELECTOR)
        for target, feeder in feeders.items():
            if target in (STAGED, SILVER):
                assert case.client.command(f"SELECT count() FROM {target} FINAL") == 1, target
            else:
                assert case.client.command(f"SELECT max(_version) FROM {target} FINAL") < case.client.command(
                    f"SELECT max(_version) FROM {feeder} FINAL"
                ), target
        assert case.client.command(f"SELECT sum(attempts) FROM {ATTEMPTS} FINAL") == 0
    assert_storage(case, 3)


def test_next_sync_rebuilds_recreated_or_emptied_snapshots(case: Warehouse) -> None:
    add(case, "complete", 0, [1])
    add(case, "unmarked", 1, [2])
    selector = "+sonarqube__snapshots"
    case.build(selector)
    for operation in ("DROP", "TRUNCATE"):
        case.client.command(f"{operation} TABLE {SNAPSHOTS}")
        case.build(selector)
        assert case.client.query(
            f"SELECT analysis_id, snapshot_status, actual_records FROM {SNAPSHOTS} FINAL ORDER BY analysis_id"
        ).result_rows == [("complete", "complete", 2), ("unmarked", "incomplete", 2)], operation


@pytest.mark.parametrize("when", ["before", "after"], ids=["before-insert", "insert-exceeds-loss"])
def test_interrupted_line_repair_keeps_every_unstarted_analysis_waiting(case: Warehouse, when: str) -> None:
    for i in range(100):
        add(case, f"{i:03}", i, [i, i])
    case.build(SELECTOR)
    assert_storage(case, 200)
    for layer in LAYERS:
        table = layer + "line_coverage"
        case.client.command(
            f"ALTER TABLE {table} DELETE WHERE analysis_id < '090' AND file_key='file-0' SETTINGS mutations_sync=1"
        )
        assert case.client.command(f"SELECT count() FROM {table} FINAL") == 110

    if when == "after":
        seed(case.client, TENANT, SOURCE, "earlier", files=[(list(range(100)), None)], stamp=START - timedelta(days=1))
    for table in (STAGED, SILVER):
        with stop_insert(table, when):
            success, log = case.build_status(SELECTOR)
            assert not success and "Synthetic interruption" in log, log
        model = table.split(".")[1]
        if when == "after":
            assert case.client.command(f"SELECT count() FROM {table} FINAL") >= 200
        assert case.client.query(
            f"SELECT count(), sum(attempts) FROM {ATTEMPTS} FINAL WHERE model_name='{model}' AND phase='waiting'"
        ).result_rows == [(51 if when == "after" else 50, 0)]
        assert case.client.command(
            f"SELECT maxIf(_version, phase='waiting') < minIf(_version, phase='clear' AND table_rows=110) "
            f"FROM {ATTEMPTS} FINAL WHERE model_name='{model}'"
        )

    case.build(SELECTOR)
    assert_storage(case, 300 if when == "after" else 200)
    assert case.client.command(f"SELECT count() FROM {ATTEMPTS} FINAL WHERE phase != 'clear' OR attempts != 0") == 0


def test_forty_long_analysis_names_fit_the_query_limit(case: Warehouse, monkeypatch: pytest.MonkeyPatch) -> None:
    for i in range(40):
        add(case, "long" * 900 + str(i), i, [i])
    execute = ClickHouseConnectionManager.execute
    sizes: list[int] = []

    def measure(self: ClickHouseConnectionManager, sql: str, *args: object, **kwargs: object) -> object:
        sizes.append(len(sql.encode()))
        return execute(self, sql, *args, **kwargs)

    monkeypatch.setattr(ClickHouseConnectionManager, "execute", measure)
    case.build(SELECTOR)
    assert max(sizes) < 256 * 1024
    assert_storage(case, 40)


def test_lines_that_change_during_a_sync_are_reported_and_recover_at_the_next_sync(case: Warehouse) -> None:
    analyses = ("arriving", "short-files", "short-snapshot", "short-snapshot-latest")
    for i, analysis in enumerate(analyses):
        seed(case.client, TENANT, SOURCE, analysis, files=[([i, i], None)])
    second_line = "record_type='coverage' AND line_number=2 AND analysis_id"
    columns, latest = take(case, f"{second_line} = 'short-snapshot-latest'")
    latest[0][columns.index("_airbyte_extracted_at")] = START + timedelta(seconds=1)
    restore(case, columns, latest)
    arriving = take(case, f"{second_line} = 'arriving'")
    lost: list[list[object]] = []

    def change_before_snapshots() -> None:
        restore(case, *arriving)
        lost.extend(take(case, f"{second_line} LIKE 'short-snapshot%'")[1])

    def change_before_files() -> None:
        lost.extend(take(case, f"{second_line} = 'short-files'")[1])

    with (
        stop_insert(SNAPSHOTS, "before", event=change_before_snapshots),
        stop_insert("staging.sonarqube__files", "before", event=change_before_files),
    ):
        case.build(SELECTOR)

    start = int(START.timestamp())
    assert case.client.query(
        "SELECT analysis_id, snapshot_status, actual_records, expected_records, toUnixTimestamp(_airbyte_extracted_at) "
        f"FROM {SNAPSHOTS} FINAL ORDER BY analysis_id"
    ).result_rows == [
        ("arriving", "complete", 3, 3, start),
        ("short-files", "complete", 3, 3, start),
        ("short-snapshot", "incomplete", 2, 3, start),
        ("short-snapshot-latest", "incomplete", 2, 3, start),
    ]
    assert case.client.query(
        "SELECT analysis_id, line_count FROM staging.sonarqube__files FINAL ORDER BY analysis_id"
    ).result_rows == [("arriving", 2), ("short-files", 1)]
    assert case.client.query("SELECT analysis_id FROM silver.class_quality_files FINAL").result_rows == [("arriving",)]
    assert case.client.query(
        f"SELECT analysis_id, model_name, attempts FROM {ATTEMPTS} FINAL WHERE attempts > 0"
    ).result_rows == [("short-files", "sonarqube__files", 1)]
    assert audit(case) == {
        STAGING_CHECK: [
            ("project", "main", "short-files", "sonarqube__files", 1),
            ("project", "main", "short-files", "sonarqube__line_coverage", 0),
            ("project", "main", "short-snapshot", "sonarqube__snapshots", 0),
            ("project", "main", "short-snapshot-latest", "sonarqube__snapshots", 0),
        ],
        SILVER_CHECK: [
            ("project", "main", "short-files", "class_quality_files", 0),
            ("project", "main", "short-files", "class_quality_line_coverage", 0),
        ],
    }

    restore(case, columns, lost)
    case.build(SELECTOR)
    assert_storage(case, 8)
    assert case.client.command(f"SELECT sum(attempts) FROM {ATTEMPTS} FINAL") == 0
    assert audit(case) == {STAGING_CHECK: [], SILVER_CHECK: []}
