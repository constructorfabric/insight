from collections.abc import Sequence
from datetime import UTC, datetime, timedelta

import pytest
from dbt.adapters.clickhouse.connections import ClickHouseConnectionManager
from test_line_coverage import SELECTOR, START, seed
from test_sonarqube_drain import ATTEMPTS, BRONZE, LAYERS, add, assert_storage, audit, bronze, read, stop_insert
from two_tenants import SOURCE, TENANT, Warehouse


def restore(case: Warehouse, columns: Sequence[str], rows: Sequence[Sequence[object]]) -> None:
    stamped = [[v.replace(tzinfo=UTC) if isinstance(v, datetime) else v for v in row] for row in rows]
    case.client.insert(BRONZE, stamped, column_names=list(columns))


@pytest.mark.parametrize(
    "table", ["staging.sonarqube__snapshots", "staging.sonarqube__files", "silver.class_quality_files"]
)
@pytest.mark.parametrize("when", ["before", "during", "after"])
@pytest.mark.parametrize("reread", [False, True])
def test_interrupted_snapshots_and_files_resume_only_incomplete_analyses(
    case: Warehouse, table: str, when: str, reread: bool
) -> None:
    if reread:
        add(case, "a", 0, [1, 2])
        add(case, "b", 0, [3, 4])
        case.build(SELECTOR)
    add(case, "a", 1, [5, 6])
    add(case, "b", 1, [7, 8])
    with stop_insert(table, when):
        success, log = case.build_status(SELECTOR)
        assert not success and "Synthetic interruption" in log, log

    model = table.split(".")[1]
    assert (
        case.client.command(f"SELECT count() FROM {ATTEMPTS} FINAL WHERE model_name='{model}' AND phase='started'") == 2
    )
    case.build(SELECTOR)
    assert_storage(case, 8 if reread else 4)
    assert case.client.command(f"SELECT count() FROM {ATTEMPTS} WHERE model_name='{model}' AND attempts > 0") == 0
    assert case.client.command(f"SELECT count() FROM {ATTEMPTS} FINAL WHERE phase != 'clear'") == 0


def test_a_new_read_after_the_snapshot_insert_waits_without_a_failure(case: Warehouse) -> None:
    add(case, "a", 0, [1])
    with stop_insert("staging.sonarqube__snapshots", "after", event=lambda: add(case, "a", 1, [2])):
        case.build("+sonarqube__snapshots")
    assert case.client.command(f"SELECT sum(attempts) FROM {ATTEMPTS} FINAL") == 0
    case.build(SELECTOR)
    assert read(case) == bronze(case)
    assert [row[-1] for row in read(case)] == [2]


@pytest.mark.parametrize("same_time", [False, True])
def test_second_read_resumes_after_the_last_complete_read(case: Warehouse, same_time: bool) -> None:
    add(case, "a", 0, [1, 2])
    case.build(SELECTOR)
    previous = read(case)
    add(case, "a", 1, [3, 4])
    marker = case.client.query(f"SELECT * FROM {BRONZE} FINAL WHERE record_type='complete'")
    case.client.command(f"ALTER TABLE {BRONZE} DELETE WHERE record_type='complete' SETTINGS mutations_sync=1")
    case.build(SELECTOR)
    assert read(case) == previous
    row = dict(zip(marker.column_names, marker.result_rows[0], strict=True))
    row["_airbyte_extracted_at"] = START + timedelta(days=1, seconds=0 if same_time else 1)
    restore(case, list(row), [list(row.values())])
    case.build(SELECTOR)
    assert_storage(case, 4)


@pytest.mark.parametrize(
    ("target", "feeder"),
    [
        ("silver.class_quality_files", "staging.sonarqube__files"),
        ("silver.mtr_quality_file_coverage", "silver.class_quality_files"),
        ("silver.class_quality_analyses", "staging.sonarqube__analyses"),
        ("silver.mtr_quality_project_coverage", "silver.class_quality_analyses"),
    ],
)
def test_a_copy_never_publishes_a_version_that_arrives_after_selection(
    case: Warehouse, target: str, feeder: str
) -> None:
    add(case, "a", 0, [1])
    case.build(SELECTOR)
    previous = read(case)
    add(case, "a", 1, [2])

    def overlap() -> None:
        change = ", 'unchecked' AS content_hash" if target == "silver.class_quality_files" else ""
        case.client.command(
            f"INSERT INTO {feeder} SELECT * REPLACE (_version + 1 AS _version{change}) FROM {feeder} FINAL"
        )

    with stop_insert(target, "before", event=overlap):
        case.build(SELECTOR)
    assert case.client.command(f"SELECT max(_version) FROM {target} FINAL") < case.client.command(
        f"SELECT max(_version) FROM {feeder} FINAL"
    )
    if target == "silver.class_quality_files":
        assert read(case) == previous
    assert case.client.command(f"SELECT sum(attempts) FROM {ATTEMPTS} FINAL") == 0


def test_empty_revision_and_absent_revision_share_a_null_state(case: Warehouse) -> None:
    add(case, "a", 0, [1])
    add(case, "b", 1, [1])
    case.client.command(
        f"""ALTER TABLE {BRONZE} UPDATE metadata='{{"lineHits":1,"scmRevision":""}}'
        WHERE analysis_id='a' AND record_type='coverage' SETTINGS mutations_sync=1"""
    )
    case.build(SELECTOR)
    assert_storage(case, 1)
    for layer in LAYERS:
        assert case.client.query(f"SELECT scm_revision FROM {layer}line_coverage FINAL").result_rows == [(None,)]


@pytest.mark.parametrize("damage", ["extra", "substituted", "outdated"])
def test_copy_check_detects_extra_substituted_and_outdated_rows(case: Warehouse, damage: str) -> None:
    add(case, "a", 0, [1, 2])
    case.build(SELECTOR)
    target = "silver.mtr_quality_file_coverage"
    if damage == "outdated":
        saved = case.client.query(f"SELECT * REPLACE (toUInt64(1) AS _version) FROM {target} FINAL")
        case.client.command(f"TRUNCATE TABLE {target}")
        case.client.insert(target, saved.result_rows, column_names=saved.column_names)
    else:
        case.client.command(
            f"INSERT INTO {target} SELECT * REPLACE (concat(unique_key, '-extra') AS unique_key) FROM {target} FINAL WHERE file_key='file-0'"
        )
        if damage == "substituted":
            case.client.command(f"ALTER TABLE {target} DELETE WHERE file_key='file-1' SETTINGS mutations_sync=1")
    assert audit(case, "assert_sonarqube_silver_copies") == [("project", "main", "a", "mtr_quality_file_coverage", 0)]


@pytest.mark.parametrize("target", ["staging.sonarqube__line_coverage", "silver.class_quality_line_coverage"])
def test_a_line_batch_uses_only_the_selected_file_version(case: Warehouse, target: str) -> None:
    add(case, "a", 0, [1])

    def overlap() -> None:
        case.client.command(
            "INSERT INTO staging.sonarqube__files SELECT * REPLACE (_version + 1 AS _version) FROM staging.sonarqube__files FINAL"
        )

    with stop_insert(target, "before", event=overlap):
        case.build(SELECTOR)
    assert case.client.command(f"SELECT count() FROM {target} FINAL") == 0
    assert read(case) == []
    case.build(SELECTOR)
    assert_storage(case, 1)
    assert case.client.command(f"SELECT sum(attempts) FROM {ATTEMPTS} FINAL") == 0


def test_a_late_line_at_the_marker_time_completes_the_snapshot(case: Warehouse) -> None:
    add(case, "a", 0, [1])
    line = case.client.query(f"SELECT * FROM {BRONZE} FINAL WHERE record_type='coverage'")
    case.client.command(f"ALTER TABLE {BRONZE} DELETE WHERE record_type='coverage' SETTINGS mutations_sync=1")
    case.build(SELECTOR)
    assert read(case) == []
    restore(case, line.column_names, line.result_rows)
    case.build(SELECTOR)
    assert_storage(case, 1)


@pytest.mark.parametrize("operation", ["DROP", "TRUNCATE"], ids=["recreated", "emptied"])
def test_next_sync_rebuilds_recreated_or_emptied_snapshots(case: Warehouse, operation: str) -> None:
    add(case, "complete", 0, [1])
    add(case, "unmarked", 1, [2])
    case.build(SELECTOR)
    table = "staging.sonarqube__snapshots"
    case.client.command(f"{operation} TABLE {table}")
    case.build(SELECTOR)
    assert case.client.query(
        f"SELECT analysis_id, snapshot_status, actual_records FROM {table} FINAL ORDER BY analysis_id"
    ).result_rows == [("complete", "complete", 2), ("unmarked", "incomplete", 2)]


@pytest.mark.parametrize("analysis", ["short", "unmarked"])
def test_an_unchanged_incomplete_read_is_not_inserted_again(case: Warehouse, analysis: str) -> None:
    add(case, analysis, 0, [1])
    case.build(SELECTOR)
    query = f"SELECT run_id FROM {ATTEMPTS} FINAL WHERE model_name='sonarqube__snapshots'"
    first = case.client.command(query)
    assert first
    case.build(SELECTOR)
    assert case.client.command(query) == first


def test_incomplete_read_counts_late_rows_before_the_marker_arrives(case: Warehouse) -> None:
    add(case, "unmarked", 0, [1])
    case.build(SELECTOR)
    add(case, "unmarked", 0, [1, 2])
    case.build(SELECTOR)
    assert case.client.query(
        "SELECT snapshot_status, actual_records FROM staging.sonarqube__snapshots FINAL"
    ).result_rows == [("incomplete", 4)]


@pytest.mark.parametrize("layer", LAYERS, ids=["staging", "silver"])
@pytest.mark.parametrize("when", ["before", "after"], ids=["before-insert", "insert-exceeds-loss"])
def test_interrupted_line_repair_keeps_every_unstarted_analysis_waiting(case: Warehouse, layer: str, when: str) -> None:
    for i in range(100):
        add(case, f"{i:03}", i, [i, i])
    case.build(SELECTOR)
    assert_storage(case, 200)
    table = layer + "line_coverage"
    case.client.command(
        f"ALTER TABLE {table} DELETE WHERE analysis_id < '090' AND file_key='file-0' SETTINGS mutations_sync=1"
    )
    assert case.client.command(f"SELECT count() FROM {table} FINAL") == 110

    if when == "after":
        seed(case.client, TENANT, SOURCE, "earlier", files=[(list(range(100)), None)], stamp=START - timedelta(days=1))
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


def test_a_partial_second_read_waits_for_its_last_line_without_repeating(case: Warehouse) -> None:
    add(case, "a", 0, [1])
    case.build(SELECTOR)
    previous = read(case)
    add(case, "a", 1, [2])
    line = case.client.query(f"SELECT * FROM {BRONZE} FINAL WHERE record_type='coverage'")
    case.client.command(
        f"ALTER TABLE {BRONZE} DELETE WHERE record_type='coverage' AND _airbyte_extracted_at={{stamp:DateTime64(3)}} "
        "SETTINGS mutations_sync=1",
        parameters={"stamp": START + timedelta(days=1)},
    )
    case.build(SELECTOR)
    assert read(case) == previous
    query = f"SELECT run_id FROM {ATTEMPTS} FINAL WHERE model_name='sonarqube__snapshots'"
    partial = case.client.command(query)
    case.build(SELECTOR)
    assert case.client.command(query) == partial

    restore(case, line.column_names, line.result_rows)
    case.build(SELECTOR)
    assert_storage(case, 2)


@pytest.mark.parametrize(
    ("model", "latest_hidden"),
    [("sonarqube__snapshots", False), ("sonarqube__snapshots", True), ("sonarqube__files", False)],
)
def test_a_short_bronze_read_recovers_at_the_next_sync(case: Warehouse, model: str, latest_hidden: bool) -> None:
    seed(case.client, TENANT, SOURCE, "a", files=[([1, 2], None)])
    line = case.client.query(f"SELECT * FROM {BRONZE} FINAL WHERE record_type='coverage' AND line_number=2")
    row = dict(zip(line.column_names, line.result_rows[0], strict=True))
    if latest_hidden:
        row["_airbyte_extracted_at"] = START + timedelta(seconds=1)
        restore(case, list(row), [list(row.values())])

    def hide_line() -> None:
        case.client.command(
            f"ALTER TABLE {BRONZE} DELETE WHERE record_type='coverage' AND line_number=2 SETTINGS mutations_sync=1"
        )

    with stop_insert(f"staging.{model}", "before", event=hide_line):
        case.build(SELECTOR)

    staging_check = "assert_sonarqube_complete_snapshot_counts"
    silver_check = "assert_sonarqube_silver_copies"
    if model == "sonarqube__snapshots":
        assert case.client.query(
            "SELECT snapshot_status, actual_records, expected_records, toUnixTimestamp(_airbyte_extracted_at) "
            "FROM staging.sonarqube__snapshots FINAL"
        ).result_rows == [("incomplete", 2, 3, int(START.timestamp()))]
        assert audit(case, staging_check) == [("project", "main", "a", model, 0)]
    else:
        assert case.client.command("SELECT line_count FROM staging.sonarqube__files FINAL") == 1
        assert audit(case, staging_check) == [
            ("project", "main", "a", "sonarqube__files", 1),
            ("project", "main", "a", "sonarqube__line_coverage", 0),
        ]
        assert audit(case, silver_check) == [
            ("project", "main", "a", "class_quality_files", 0),
            ("project", "main", "a", "class_quality_line_coverage", 0),
        ]

    assert case.client.command("SELECT count() FROM silver.class_quality_files FINAL") == 0
    assert case.client.command(f"SELECT sum(attempts) FROM {ATTEMPTS} FINAL") == (model == "sonarqube__files")
    restore(case, list(row), [list(row.values())])
    case.build(SELECTOR)
    assert_storage(case, 2)
    assert case.client.command(f"SELECT sum(attempts) FROM {ATTEMPTS} FINAL") == 0
    assert audit(case, staging_check) == []
    assert audit(case, silver_check) == []


def test_a_line_arriving_between_discovery_and_insert_costs_no_failure(case: Warehouse) -> None:
    add(case, "a", 0, [1])
    line = case.client.query(f"SELECT * FROM {BRONZE} FINAL WHERE record_type='coverage'")
    case.client.command(f"ALTER TABLE {BRONZE} DELETE WHERE record_type='coverage' SETTINGS mutations_sync=1")

    def restore_line() -> None:
        restore(case, line.column_names, line.result_rows)

    with stop_insert("staging.sonarqube__snapshots", "before", event=restore_line):
        case.build(SELECTOR)
    assert_storage(case, 1)
    assert case.client.command(f"SELECT sum(attempts) FROM {ATTEMPTS} FINAL") == 0


def test_idle_sync_inserts_nothing_for_complete_incomplete_and_reread_analyses(case: Warehouse) -> None:
    add(case, "complete", 0, [1])
    add(case, "unmarked", 0, [2])
    seed(case.client, TENANT, SOURCE, "reread", project=(1, 0, "100"), files=[([3], None)])
    case.build(SELECTOR)
    add(case, "reread", 1, [4])
    case.build(SELECTOR)
    assert case.client.query(
        f"""
        SELECT s.analysis_id, s.snapshot_status, s.read_signature = a.input_version
        FROM staging.sonarqube__snapshots AS s FINAL
        INNER JOIN {ATTEMPTS} AS a FINAL USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
        WHERE a.model_name='sonarqube__snapshots'
        ORDER BY s.analysis_id
        """
    ).result_rows == [("complete", "complete", 1), ("reread", "complete", 1), ("unmarked", "incomplete", 1)]
    assert [row[-1] for row in read(case)] == [1, 4]

    start = case.client.command("SELECT toUnixTimestamp64Micro(now64(6))")
    for _ in range(2):
        case.build(SELECTOR)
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
