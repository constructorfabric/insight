from __future__ import annotations

import re
import subprocess
from collections.abc import Callable, Iterator
from contextlib import contextmanager
from datetime import timedelta

import pytest
from dbt.adapters.clickhouse.connections import ClickHouseConnectionManager
from dbt.cli.main import dbtRunner
from test_line_coverage import MODELS, SELECTOR, START, seed
from two_tenants import DBT, SOURCE, TENANT, Warehouse

LAYERS = ("staging.sonarqube__", "silver.class_quality_")
ATTEMPTS = "staging.sonarqube__attempts"
BRONZE = "bronze_sonarqube.file_snapshots"
STAGED = "staging.sonarqube__line_coverage"
SILVER = "silver.class_quality_line_coverage"


def read(case: Warehouse, layer: str = LAYERS[1]) -> list[tuple[object, ...]]:
    return case.client.query(
        f"""
        SELECT f.insight_source_id, f.analysis_id, f.file_path, l.line_number, l.line_hits
        FROM {layer}files AS f FINAL
        INNER JOIN {layer}line_coverage AS l FINAL
            USING (insight_tenant_id, insight_source_id, project_key, branch, file_key, content_hash)
        WHERE f.insight_tenant_id = {{tenant:String}} AND f.project_key = 'project' AND f.branch = 'main'
        ORDER BY ALL
        """,
        parameters={"tenant": TENANT},
    ).result_rows


def bronze(case: Warehouse) -> list[tuple[object, ...]]:
    return case.client.query(
        f"""
        SELECT insight_source_id, analysis_id, concat(file_key, '.py'), line_number,
               JSONExtract(metadata, 'lineHits', 'Nullable(UInt64)')
        FROM {BRONZE} FINAL
        WHERE record_type = 'coverage'
        ORDER BY ALL
        """
    ).result_rows


def add(case: Warehouse, analysis: str, day: int, hits: list[int | None], source: str = SOURCE) -> None:
    seed(case.client, TENANT, source, analysis, files=[([n], None) for n in hits], stamp=START + timedelta(days=day))


def assert_storage(case: Warehouse, count: int) -> None:
    for layer in LAYERS:
        assert case.client.command(f"SELECT count() FROM {layer}line_coverage") == count, layer
        assert read(case, layer) == bronze(case), layer


def test_only_changed_files_add_rows_and_the_join_recovers_each_analysis(case: Warehouse) -> None:
    add(case, "a", 0, [0, None, 2])
    case.build(SELECTOR)
    assert_storage(case, 3)

    add(case, "b", 1, [0, 0, 2])
    case.build(SELECTOR)
    assert_storage(case, 4)

    add(case, "c", 2, [0, None, 2])
    case.build(SELECTOR)
    assert_storage(case, 4)

    add(case, "a", 3, [7, None, 2])
    case.build(SELECTOR)
    assert_storage(case, 5)


def test_matching_analysis_ids_in_different_sources_never_share_states(case: Warehouse) -> None:
    add(case, "same", 0, [1, 2], "a")
    add(case, "same", 0, [1, 3], "b")
    case.build(SELECTOR)
    assert_storage(case, 4)


def test_each_line_field_and_its_position_contribute_to_the_hash(case: Warehouse) -> None:
    for i, data in enumerate(
        ("{}", '{"conditions":0}', '{"coveredConditions":0}', '{"scmRevision":"0"}', '{"lineHits":0}')
    ):
        add(case, str(i), i, [None])
        case.client.command(
            f"ALTER TABLE {BRONZE} UPDATE metadata={{data:String}} "
            "WHERE analysis_id={id:String} AND record_type='coverage' SETTINGS mutations_sync=1",
            parameters={"data": data, "id": str(i)},
        )
    for name, hits in (("forward", [1, 2]), ("reverse", [2, 1])):
        seed(case.client, TENANT, SOURCE, name, files=[(hits, None)])
    case.build(SELECTOR)
    assert_storage(case, 9)


@contextmanager
def stop_insert(table: str, when: str, batch: int = 1, event: Callable[[], None] | None = None) -> Iterator[None]:
    execute = ClickHouseConnectionManager.execute
    calls = 0

    def interrupt(self: ClickHouseConnectionManager, sql: str, *args: object, **kwargs: object) -> object:
        nonlocal calls
        if sql.lstrip().replace("`", "").startswith(f"INSERT INTO {table} "):
            calls += 1
            if calls == batch:
                if event is not None:
                    if when == "after":
                        result = execute(self, sql, *args, **kwargs)
                        event()
                        return result
                    event()
                    return execute(self, sql, *args, **kwargs)
                if when == "during":
                    body, settings = sql.split("-- settings_section", 1)
                    execute(self, body + " LIMIT 1 " + settings, *args, **kwargs)
                elif when == "after":
                    execute(self, sql, *args, **kwargs)
                raise RuntimeError("Synthetic interruption")
        return execute(self, sql, *args, **kwargs)

    with pytest.MonkeyPatch.context() as patch:
        patch.setattr(ClickHouseConnectionManager, "execute", interrupt)
        yield
    assert calls == batch


@pytest.mark.parametrize("when", ["before", "during", "after"])
@pytest.mark.parametrize("reread", [False, True])
@pytest.mark.parametrize("target", [STAGED, SILVER])
def test_interrupted_insert_resumes_without_duplicate_lines_or_false_failures(
    case: Warehouse, when: str, reread: bool, target: str
) -> None:
    if reread:
        add(case, "a", 0, [1, 2])
        case.build(SELECTOR)
    add(case, "a", 1, [3, 4])
    with stop_insert(target, when):
        success, log = case.build_status(SELECTOR)
        assert not success and "Synthetic interruption" in log, log

    initial = 2 if reread else 0
    inserted = {"before": 0, "during": 1, "after": 2}[when]
    assert case.client.command(f"SELECT count() FROM {target}") == initial + inserted
    assert case.client.command(f"SELECT count() FROM {ATTEMPTS} FINAL WHERE phase='started'") == 1
    if reread:
        assert [row[-1] for row in read(case)] == [1, 2]

    case.build(SELECTOR)
    assert_storage(case, initial + 2)
    assert case.client.command(f"SELECT count() FROM {ATTEMPTS} FINAL WHERE attempts != 0 OR phase != 'clear'") == 0
    if when == "after":
        assert (
            case.client.command(
                f"SELECT count() FROM {ATTEMPTS} WHERE model_name='{target.split('.')[1]}' AND attempts > 0"
            )
            == 0
        )


def test_failed_silver_line_copy_keeps_previous_file_states(case: Warehouse) -> None:
    add(case, "a", 0, [1, 2])
    case.build(SELECTOR)
    previous = read(case)
    add(case, "a", 1, [3, 4])
    with stop_insert(SILVER, "during"):
        success, log = case.build_status(SELECTOR)
        assert not success and "Synthetic interruption" in log, log

    assert read(case) == previous
    case.build(SELECTOR)
    assert_storage(case, 4)


def test_one_sync_drains_a_hundred_and_resumes_a_refresh_after_one_batch(case: Warehouse) -> None:
    for i in range(100):
        add(case, f"{i:03}", i, [i, 1])
    case.build(SELECTOR)
    assert_storage(case, 101)
    baseline = read(case)
    assert len(baseline) == 200
    for model in MODELS:
        if model != "class_quality_line_coverage":
            assert case.client.command(f"SELECT uniqExact(analysis_id) FROM silver.{model} FINAL") == 100, model

    with stop_insert("silver.class_quality_files", "after"):
        success, log = case.build_status(SELECTOR, full_refresh=True)
        assert not success and "Synthetic interruption" in log, log
    assert len(read(case)) == 80
    case.build(SELECTOR)
    assert read(case) == baseline
    assert_storage(case, 101)


def audit(case: Warehouse, name: str) -> list[tuple[object, ...]]:
    result = dbtRunner().invoke(
        ["test", "--project-dir", str(DBT), "--profiles-dir", str(case.profile), "--select", name, "--quiet"]
    )
    assert result.success, result.exception
    return case.client.query(
        f"SELECT project_key, branch, analysis_id, model_name, failures FROM dbt_test__audit.{name} ORDER BY ALL"
    ).result_rows


@pytest.mark.parametrize("target", ["sonarqube__snapshots", "sonarqube__line_coverage", "class_quality_line_coverage"])
def test_failed_group_isolates_one_analysis_and_reports_only_its_three_failures(case: Warehouse, target: str) -> None:
    case.build(SELECTOR)
    for i in range(11):
        add(case, f"{i:02}", i, [i, 1])
    schema = "silver" if target.startswith("class_") else "staging"
    case.client.command(f"ALTER TABLE {schema}.{target} ADD CONSTRAINT reject_first CHECK analysis_id != '00'")

    for attempt in range(4):
        success, log = case.build_status(SELECTOR)
        assert not success and target in log and "00" in log, log
        assert read(case) == []
        assert case.client.query(
            f"SELECT attempts, solo FROM {ATTEMPTS} FINAL WHERE model_name='{target}' AND analysis_id='00'"
        ).result_rows == [(max(0, attempt - 1), int(attempt > 0))], attempt

    case.build(SELECTOR)
    assert read(case) == [row for row in bronze(case) if row[1] != "00"]
    assert case.client.command(f"SELECT count() FROM {SILVER} FINAL") == 11
    check = "assert_sonarqube_complete_snapshot_counts"
    expected = [("project", "main", "00", target, 3)]
    if schema == "silver":
        check = "assert_sonarqube_silver_copies"
        expected.insert(0, ("project", "main", "00", "class_quality_files", 0))
    assert audit(case, check) == expected
    case.set_removed("sonarqube", True, version=1)
    assert audit(case, check) == []
    case.set_removed("sonarqube", False, version=2)
    case.build(SELECTOR, full_refresh=True)
    assert_storage(case, 12)
    assert case.client.command(f"SELECT sum(attempts) FROM {ATTEMPTS} FINAL") == 0


def heal_sql() -> str:
    script = (DBT.parent / "scripts/apply-ch-migrations.sh").read_text()
    block = re.search(r"^heal_sonarqube_coverage\(\).*?^heal_sonarqube_attempts$", script, re.DOTALL | re.MULTILINE)
    assert block
    shell = "set -eu\nch_table_exists() { return 0; }\nrun_ch() { cat; }\n" + block.group()
    return subprocess.run(["bash", "-c", shell], capture_output=True, check=True, text=True, timeout=10).stdout


@pytest.mark.parametrize("missing", [False, True])
def test_upgrade_reads_legacy_and_new_states_and_ignores_old_attempts(case: Warehouse, missing: bool) -> None:
    add(case, "old", 0, [7])
    case.build(SELECTOR)
    key = case.client.command(f"SELECT unique_key FROM {BRONZE} FINAL WHERE record_type='coverage'")
    for layer in LAYERS:
        table = layer + "line_coverage"
        stored = case.client.query(f"SELECT * FROM {table} FINAL")
        row = dict(zip(stored.column_names, stored.result_rows[0], strict=True))
        row["unique_key"] = key
        case.client.command(f"TRUNCATE TABLE {table}")
        if not missing:
            case.client.insert(table, [list(row.values())], column_names=list(row))
        case.client.command(f"ALTER TABLE {layer}files DROP COLUMN line_count, DROP COLUMN content_hash")
        case.client.command(f"ALTER TABLE {layer}line_coverage DROP INDEX IF EXISTS sq_state")
        case.client.command(f"ALTER TABLE {layer}line_coverage DROP COLUMN content_hash")

    case.client.command("ALTER TABLE staging.sonarqube__snapshots DROP COLUMN read_signature")
    case.client.command(f"TRUNCATE TABLE {ATTEMPTS}")
    for column in (
        "project_key",
        "branch",
        "analysis_id",
        "model_name",
        "phase",
        "solo",
        "run_id",
        "first_at",
        "input_version",
        "table_rows",
        "table_id",
    ):
        case.client.command(f"ALTER TABLE {ATTEMPTS} DROP COLUMN {column}")
    case.client.command(
        f"INSERT INTO {ATTEMPTS} SELECT insight_tenant_id, insight_source_id, "
        'concat(insight_tenant_id, \'-\', insight_source_id, \'-["project","main","new"]-file\'), '
        "snapshot_extracted_at + INTERVAL 1 DAY, 3, _version FROM staging.sonarqube__snapshots FINAL"
    )
    for statement in (heal_sql() * 2).split(";"):
        if statement.strip():
            case.client.command(statement)
    add(case, "new", 1, [7])
    case.build(SELECTOR)
    assert_storage(case, 2)
    for layer in LAYERS:
        assert case.client.query(
            f"SELECT content_hash, line_count FROM {layer}files FINAL WHERE analysis_id='old'"
        ).result_rows == [("analysis:old", None)]
        assert case.client.command(f"SELECT unique_key FROM {layer}line_coverage FINAL WHERE analysis_id='old'") == key


def test_each_analysis_reports_a_missing_shared_state_even_when_the_total_matches(case: Warehouse) -> None:
    for analysis in ("a", "b"):
        add(case, analysis, 0, [1, 2])
    case.build(SELECTOR)
    assert_storage(case, 2)
    for layer, check in zip(
        LAYERS, ("assert_sonarqube_complete_snapshot_counts", "assert_sonarqube_silver_copies"), strict=True
    ):
        table = layer + "line_coverage"
        case.client.command(f"ALTER TABLE {table} DELETE WHERE file_key='file-0' SETTINGS mutations_sync=1")
        case.client.command(
            f"INSERT INTO {table} SELECT * REPLACE (concat(unique_key, '-extra') AS unique_key, 2 AS line_number) "
            f"FROM {table} FINAL WHERE file_key='file-1'"
        )
        model = table.split(".")[1]
        assert audit(case, check) == [("project", "main", analysis, model, 0) for analysis in ("a", "b")]


def test_silver_stops_after_three_interrupted_solo_copies_and_admits_later_work(case: Warehouse) -> None:
    add(case, "stuck", 0, [1])
    for _ in range(3):
        with stop_insert(SILVER, "before"):
            success, log = case.build_status(SELECTOR)
            assert not success and "Synthetic interruption" in log, log

    add(case, "later", 1, [2])
    case.build(SELECTOR)
    assert read(case) == [(SOURCE, "later", "file-0.py", 1, 2)]
    assert audit(case, "assert_sonarqube_silver_copies") == [
        ("project", "main", "stuck", "class_quality_files", 0),
        ("project", "main", "stuck", "class_quality_line_coverage", 3),
    ]
