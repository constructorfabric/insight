"""CI and deployment metrics leave out a removed connector instance.

The CI and deployment classes refuse a full refresh, because they hold history that
the source no longer has. So the rebuild after a removal leaves their rows, and gold
does not read the rows of the removed instance.
"""

from __future__ import annotations

import pytest
from git_rows import key
from test_bitbucket_cloud import _pipeline
from test_github import _workflow_run
from two_tenants import OTHER_TENANT, SOURCE, TENANT, Warehouse

REPO = "acme/platform"
CREATED = "2026-01-02T10:00:00Z"
CI = "+ci_metric_observations"
CLASSES = ("class_git_ci_runs", "class_git_deployments", "class_git_deployment_events")
EACH = [{"measure_key": "deployments", "value": 1}, {"measure_key": "runs", "value": 1}]
BOTH = [{"measure_key": "deployments", "value": 2}, {"measure_key": "runs", "value": 2}]


def _bitbucket(case: Warehouse, tenant: str) -> None:
    _pipeline(case, tenant, 1, "0" * 40)
    case.insert(
        "bronze_bitbucket_cloud.deployments",
        tenant,
        {
            "unique_key": key(tenant, REPO, "deployment"),
            "repo_full_name": REPO,
            "uuid": "{deployment}",
            "version": 1,
            "state_name": "COMPLETED",
            "state_status": "SUCCESSFUL",
            "environment_name": "production",
            "environment_type": "Production",
            "created_on": CREATED,
            "last_update_time": CREATED,
        },
    )


def _github(case: Warehouse, tenant: str) -> None:
    _workflow_run(case, tenant, 2, "0" * 40)
    shared = {"repo_full_name": REPO, "environment": "production", "created_at": CREATED}
    case.insert(
        "bronze_github.deployments", tenant, {"unique_key": key(tenant, REPO, "deployment", 5), "id": 5, **shared}
    )
    case.insert(
        "bronze_github.deployment_statuses",
        tenant,
        {"unique_key": key(tenant, REPO, "status", 6), "id": 6, "deployment_id": 5, "state": "success", **shared},
    )


def _served(case: Warehouse) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT insight_tenant_id, measure_key, toInt64(sum(value)) AS value FROM insight.ci_metric_observations"
        " WHERE measure_key IN ('runs', 'deployments')"
        " GROUP BY insight_tenant_id, measure_key ORDER BY insight_tenant_id, measure_key"
    )


@pytest.fixture
def loaded(case: Warehouse) -> Warehouse:
    """Two connectors of one tenant with the same source id, and one of them for the other tenant."""
    _bitbucket(case, OTHER_TENANT)
    _bitbucket(case, TENANT)
    _github(case, TENANT)
    case.build(CI)
    assert _served(case) == {OTHER_TENANT: EACH, TENANT: BOTH}
    case.set_removed("bitbucket-cloud", True, version=1)
    return case


def test_the_rebuild_after_a_removal_hides_only_the_removed_instance_and_keeps_its_history(loaded: Warehouse) -> None:
    loaded.build("ci_metric_evidence ci_metric_observations " + " ".join(CLASSES), full_refresh=True)

    assert _served(loaded) == {OTHER_TENANT: EACH, TENANT: EACH}
    for name in CLASSES:
        history = loaded.client.query(
            f"SELECT count() FROM silver.{name} FINAL WHERE data_source = 'insight_bitbucket_cloud'"
            f" AND insight_tenant_id = '{TENANT}' AND insight_source_id = '{SOURCE}'"
        ).result_rows
        assert history == [(1,)], name


def test_an_instance_that_is_configured_again_counts_again_at_its_next_build(loaded: Warehouse) -> None:
    loaded.set_removed("bitbucket-cloud", False, version=2)

    loaded.build(CI)

    assert _served(loaded) == {OTHER_TENANT: EACH, TENANT: BOTH}
