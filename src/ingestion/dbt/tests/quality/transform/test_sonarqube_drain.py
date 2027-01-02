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
STOPS = ("staging.sonarqube__snapshots", "staging.sonarqube__files", STAGED, SILVER, "silver.class_quality_files")
STAGING_CHECK = "assert_sonarqube_complete_snapshot_counts"
SILVER_CHECK = "assert_sonarqube_silver_copies"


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


def test_each_source_and_each_line_field_has_its_own_file_state(case: Warehouse) -> None:
    add(case, "same", 0, [1, 2], "a")
    add(case, "same", 0, [1, 3], "b")
    for i, data in enumerate(
        (
            "{}",
            '{"scmRevision":""}',
            '{"conditions":0}',
            '{"coveredConditions":0}',
            '{"scmRevision":"0"}',
            '{"lineHits":0}',
        )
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
    assert_storage(case, 13)
    for layer in LAYERS:
        assert case.client.query(
            f"""
            SELECT f.analysis_id, l.scm_revision
            FROM {layer}files AS f FINAL
            INNER JOIN {layer}line_coverage AS l FINAL
                USING (insight_tenant_id, insight_source_id, project_key, branch, file_key, content_hash)
            WHERE f.analysis_id IN ('0', '1', '4')
            ORDER BY f.analysis_id
            """
        ).result_rows == [("0", None), ("1", None), ("4", "0")]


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
def test_interrupted_inserts_resume_without_duplicate_lines_or_false_failures(case: Warehouse, when: str) -> None:
    def interrupt_each_insert(analyses: int) -> None:
        previous = read(case)
        stored = case.client.command(f"SELECT count() FROM {SILVER}")
        for table in STOPS:
            with stop_insert(table, when):
                success, log = case.build_status(SELECTOR)
                assert not success and "Synthetic interruption" in log, log
            model = table.split(".")[1]
            assert (
                case.client.command(
                    f"SELECT count() FROM {ATTEMPTS} FINAL WHERE model_name='{model}' AND phase='started'"
                )
                == analyses
            ), table
            if table in (STAGED, SILVER):
                inserted = {"before": 0, "during": 1, "after": 2 * analyses}[when]
                assert case.client.command(f"SELECT count() FROM {table}") == stored + inserted
            if table != STOPS[-1]:
                assert read(case) == previous, table
        case.build(SELECTOR)
        assert_storage(case, stored + 2 * analyses)
        assert case.client.command(f"SELECT count() FROM {ATTEMPTS} WHERE attempts > 0") == 0
        assert case.client.command(f"SELECT count() FROM {ATTEMPTS} FINAL WHERE phase != 'clear'") == 0

    add(case, "a", 0, [1, 2])
    case.build(SELECTOR)
    add(case, "a", 1, [3, 4])
    add(case, "b", 1, [5, 6])
    interrupt_each_insert(analyses=2)
    if when == "after":
        add(case, "a", 2, [7, 8])
        interrupt_each_insert(analyses=1)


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


def audit(case: Warehouse) -> dict[str, list[tuple[object, ...]]]:
    checks = (STAGING_CHECK, SILVER_CHECK)
    result = dbtRunner().invoke(
        ["test", "--project-dir", str(DBT), "--profiles-dir", str(case.profile), "--select", *checks, "--quiet"]
    )
    assert result.success, result.exception
    return {
        name: case.client.query(
            f"SELECT project_key, branch, analysis_id, model_name, failures FROM dbt_test__audit.{name} ORDER BY ALL"
        ).result_rows
        for name in checks
    }


def test_failed_groups_isolate_one_analysis_and_report_only_its_three_failures(case: Warehouse) -> None:
    case.build(SELECTOR)
    for i in range(13):
        add(case, f"{i:02}", i, [i, 1])
    rejected = {"staging.sonarqube__snapshots": "00", STAGED: "01", SILVER: "02"}
    for table, analysis in rejected.items():
        case.client.command(f"ALTER TABLE {table} ADD CONSTRAINT reject_one CHECK analysis_id != '{analysis}'")

    for table, analysis in rejected.items():
        model = table.split(".")[1]
        for attempt in range(4):
            success, log = case.build_status(SELECTOR)
            assert not success and model in log and analysis in log, log
            assert read(case) == []
            assert case.client.query(
                f"SELECT attempts, solo FROM {ATTEMPTS} FINAL WHERE model_name='{model}' AND analysis_id='{analysis}'"
            ).result_rows == [(max(0, attempt - 1), int(attempt > 0))], (table, attempt)
            if analysis == "00" and attempt == 0:
                add(case, "later", 13, [13, 1])
            if analysis == "00" and attempt == 1:
                assert case.client.query(f"SELECT analysis_id FROM {table} FINAL").result_rows == [("later",)]

    case.build(SELECTOR)
    assert read(case) == [row for row in bronze(case) if row[1] not in rejected.values()]
    assert case.client.command(f"SELECT count() FROM {SILVER} FINAL") == 12
    assert case.client.query(
        f"SELECT analysis_id, model_name, attempts FROM {ATTEMPTS} FINAL WHERE attempts > 0 ORDER BY analysis_id"
    ).result_rows == [(analysis, table.split(".")[1], 3) for table, analysis in rejected.items()]
    assert audit(case) == {
        STAGING_CHECK: [
            ("project", "main", "00", "sonarqube__snapshots", 3),
            ("project", "main", "01", "sonarqube__line_coverage", 3),
        ],
        SILVER_CHECK: [
            ("project", "main", "01", "class_quality_files", 0),
            ("project", "main", "01", "class_quality_line_coverage", 0),
            ("project", "main", "02", "class_quality_files", 0),
            ("project", "main", "02", "class_quality_line_coverage", 3),
        ],
    }
    case.set_removed("sonarqube", True, version=1)
    assert audit(case) == {STAGING_CHECK: [], SILVER_CHECK: []}
    case.set_removed("sonarqube", False, version=2)
    case.build(SELECTOR, full_refresh=True)
    assert_storage(case, 15)
    assert case.client.command(f"SELECT sum(attempts) FROM {ATTEMPTS} FINAL") == 0


def test_silver_stops_after_three_interrupted_solo_copies_and_admits_later_work(case: Warehouse) -> None:
    add(case, "stuck", 0, [1])
    for _ in range(3):
        with stop_insert(SILVER, "before"):
            success, log = case.build_status(SELECTOR)
            assert not success and "Synthetic interruption" in log, log

    add(case, "later", 1, [2])
    case.build(SELECTOR)
    assert read(case) == [(SOURCE, "later", "file-0.py", 1, 2)]
    assert audit(case)[SILVER_CHECK] == [
        ("project", "main", "stuck", "class_quality_files", 0),
        ("project", "main", "stuck", "class_quality_line_coverage", 3),
    ]


def heal_sql() -> str:
    script = (DBT.parent / "scripts/apply-ch-migrations.sh").read_text()
    block = re.search(r"^heal_sonarqube_coverage\(\).*?^heal_sonarqube_attempts$", script, re.DOTALL | re.MULTILINE)
    assert block
    shell = "set -eu\nch_table_exists() { return 0; }\nrun_ch() { cat; }\n" + block.group()
    return subprocess.run(["bash", "-c", shell], capture_output=True, check=True, text=True, timeout=10).stdout


def test_upgrade_reads_legacy_and_new_states_and_ignores_old_attempts(case: Warehouse) -> None:
    add(case, "old", 0, [7])
    add(case, "old-without-lines", 0, [8])
    case.build(SELECTOR)
    keys = dict(
        case.client.query(
            f"SELECT analysis_id, unique_key FROM {BRONZE} FINAL WHERE record_type='coverage'"
        ).result_rows
    )
    for layer in LAYERS:
        table = layer + "line_coverage"
        stored = case.client.query(f"SELECT * FROM {table} FINAL WHERE analysis_id='old'")
        row = dict(zip(stored.column_names, stored.result_rows[0], strict=True))
        row["unique_key"] = keys["old"]
        case.client.command(f"TRUNCATE TABLE {table}")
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
    assert_storage(case, 3)
    for layer in LAYERS:
        for analysis, key in keys.items():
            assert case.client.query(
                f"SELECT content_hash, line_count FROM {layer}files FINAL WHERE analysis_id='{analysis}'"
            ).result_rows == [(f"analysis:{analysis}", None)]
            assert (
                case.client.command(f"SELECT unique_key FROM {layer}line_coverage FINAL WHERE analysis_id='{analysis}'")
                == key
            )


def test_checks_name_each_analysis_with_missing_extra_substituted_or_outdated_rows(case: Warehouse) -> None:
    for analysis in ("a", "b"):
        add(case, analysis, 0, [1, 2])
    for i, analysis in enumerate(("extra", "outdated", "substituted"), 1):
        add(case, analysis, 0, [10 * i, 10 * i + 1])
    case.build(SELECTOR)
    assert_storage(case, 8)
    for layer in LAYERS:
        table = layer + "line_coverage"
        case.client.command(f"ALTER TABLE {table} DELETE WHERE line_hits=1 SETTINGS mutations_sync=1")
        case.client.command(
            f"INSERT INTO {table} SELECT * REPLACE (concat(unique_key, '-extra') AS unique_key, 2 AS line_number) "
            f"FROM {table} FINAL WHERE line_hits=2"
        )

    target = "silver.mtr_quality_file_coverage"
    saved = case.client.query(
        f"SELECT * REPLACE (toUInt64(1) AS _version) FROM {target} FINAL WHERE analysis_id='outdated'"
    )
    case.client.command(
        f"INSERT INTO {target} SELECT * REPLACE (concat(unique_key, '-extra') AS unique_key) FROM {target} FINAL "
        "WHERE analysis_id IN ('extra', 'substituted') AND file_key='file-0'"
    )
    case.client.command(
        f"ALTER TABLE {target} DELETE WHERE analysis_id='outdated' "
        "OR (analysis_id='substituted' AND file_key='file-1') SETTINGS mutations_sync=1"
    )
    case.client.insert(target, saved.result_rows, column_names=saved.column_names)

    assert audit(case) == {
        STAGING_CHECK: [("project", "main", analysis, "sonarqube__line_coverage", 0) for analysis in ("a", "b")],
        SILVER_CHECK: [
            *(("project", "main", analysis, "class_quality_line_coverage", 0) for analysis in ("a", "b")),
            *(
                ("project", "main", analysis, "mtr_quality_file_coverage", 0)
                for analysis in ("extra", "outdated", "substituted")
            ),
        ],
    }
