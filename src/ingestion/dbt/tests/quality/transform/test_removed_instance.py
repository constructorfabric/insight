"""The analyses of a removed SonarQube instance leave Silver, and stay in staging."""

from __future__ import annotations

from datetime import timedelta

import pytest
from test_line_coverage import MODELS, SELECTOR, SILVER, START, seed
from two_tenants import OTHER_TENANT, TENANT, Warehouse

REMOVED = (TENANT, "removed")
KEPT = [(OTHER_TENANT, "removed"), (TENANT, "kept")]
ATTEMPTS = "SELECT count() FROM staging.sonarqube__attempts FINAL WHERE insight_source_id = 'removed'"


def _instances(case: Warehouse, analysis: str) -> dict[str, list[tuple[str, str]]]:
    return {
        model: case.client.query(
            f"SELECT DISTINCT insight_tenant_id, insight_source_id FROM silver.{model} FINAL"
            " WHERE analysis_id = {analysis:String} ORDER BY ALL",
            parameters={"analysis": analysis},
        ).result_rows
        for model in MODELS
    }


def _seed_each_instance(case: Warehouse, analysis: str, day: int) -> None:
    for tenant, source in (REMOVED, *KEPT):
        seed(
            case.client,
            tenant,
            source,
            analysis,
            (1, 0, "100"),
            [([day + 1], (1, 0, "100"))],
            stamp=START + timedelta(days=day),
        )


@pytest.fixture
def loaded(case: Warehouse) -> Warehouse:
    _seed_each_instance(case, "first", day=0)
    case.build(SELECTOR)
    assert _instances(case, "first") == dict.fromkeys(MODELS, sorted([REMOVED, *KEPT]))
    case.set_removed("sonarqube", True, version=1, source="removed")
    return case


def test_the_rebuild_after_a_removal_hides_only_the_removed_instance(loaded: Warehouse) -> None:
    loaded.build(SILVER, full_refresh=True)

    assert _instances(loaded, "first") == dict.fromkeys(MODELS, KEPT)
    staged = "SELECT count() FROM staging.sonarqube__files FINAL WHERE insight_source_id = 'removed'"
    assert loaded.client.command(staged) == 2


def test_a_run_before_the_rebuild_copies_no_new_analysis_and_spends_no_attempt(loaded: Warehouse) -> None:
    _seed_each_instance(loaded, "second", day=1)
    loaded.build("tag:sonarqube")
    before = loaded.client.command(f"{ATTEMPTS} AND insight_tenant_id = '{TENANT}'")

    loaded.build(SILVER)

    assert _instances(loaded, "second") == dict.fromkeys(MODELS, KEPT)
    assert loaded.client.command(f"{ATTEMPTS} AND insight_tenant_id = '{TENANT}'") == before


def test_an_instance_that_is_configured_again_counts_again_at_its_next_build(loaded: Warehouse) -> None:
    loaded.build(SILVER, full_refresh=True)
    loaded.set_removed("sonarqube", False, version=2, source="removed")

    loaded.build(SELECTOR)

    assert _instances(loaded, "first") == dict.fromkeys(MODELS, sorted([REMOVED, *KEPT]))
