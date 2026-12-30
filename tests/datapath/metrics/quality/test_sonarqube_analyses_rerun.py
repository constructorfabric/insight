"""SonarQube staging builds again over its own rows, for every tenant it holds.

A fresh warehouse builds `sonarqube__analyses` only in full. Its incremental branch
runs from the second build on and takes again each analysis whose snapshot changed.
That branch must build under `join_use_nulls=1`.
"""

from __future__ import annotations

from pathlib import Path

import pytest
from insight_datapath import clickhouse
from insight_datapath.ch_seeder import CHSeeder
from insight_datapath.dbt_runner import DbtRunner
from insight_datapath.fixture_loader import load
from insight_datapath.instance import InstanceConfig
from insight_datapath.reset import clear
from insight_datapath.spec_runner import NEIGHBOUR_TENANT
from insight_datapath.tracked_models import TrackedModels

pytestmark = pytest.mark.fixture

SPEC = "sonarqube_analyses_rerun"
MODELS = ("sonarqube__attempts", "sonarqube__snapshots", "sonarqube__analyses")
MARKER_EXTRACT = "2030-01-02T00:00:00"


def _analyses(instance_cfg: InstanceConfig) -> list[tuple[object, ...]]:
    rows = clickhouse.query(
        instance_cfg,
        "SELECT insight_tenant_id, snapshot_status, reported_lines_to_cover"
        " FROM staging.sonarqube__analyses FINAL"
        " WHERE insight_source_id = 'sq-rerun' ORDER BY insight_tenant_id",
    )
    return [tuple(row) for row in rows]


def _marker(measure: dict[str, object]) -> dict[str, object]:
    """The completion marker of the snapshot `measure` belongs to, synced after it."""
    return {
        **measure,
        "unique_key": str(measure["unique_key"]).replace(
            '"measure","lines_to_cover"', '"complete"'
        ),
        "record_type": "complete",
        "metadata": '{"records":1,"date":"2026-12-01T10:00:00+0000"}',
        "_airbyte_extracted_at": MARKER_EXTRACT,
    }


def test_an_incremental_build_completes_the_snapshot_of_every_tenant(
    ch_seeder: CHSeeder,
    dbt_runner: DbtRunner,
    instance_cfg: InstanceConfig,
    tenant: str,
) -> None:
    fixture = load(
        Path(__file__).with_name(f"{SPEC}.test.yaml"),
        substitutions={"tenant": tenant, "neighbour": NEIGHBOUR_TENANT},
    )
    tenants = sorted((tenant, NEIGHBOUR_TENANT))
    clear(ch_seeder.cfg, ch_seeder.ledger.drain())
    ch_seeder.seed_bronze(fixture.bronze, fixture.schemas)
    tracked = TrackedModels(dbt_runner, ch_seeder)

    tracked.run(MODELS, full_refresh=True)
    assert _analyses(instance_cfg) == [(t, "incomplete", None) for t in tenants], (
        "a snapshot without its marker should build incomplete"
    )

    markers = [_marker(row) for row in fixture.bronze["bronze_sonarqube.file_snapshots"]]
    ch_seeder.seed_records("bronze_sonarqube", "file_snapshots", markers)
    tracked.run(MODELS)
    assert _analyses(instance_cfg) == [(t, "complete", 40) for t in tenants], (
        "the incremental build should complete the analysis of both tenants"
    )
