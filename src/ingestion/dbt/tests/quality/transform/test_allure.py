"""Two tenants with the same Allure source, project, launch, test case and defect ids stay apart in staging, the last layer Allure reaches.

Allure has no silver or gold consumer yet (no `silver:` tag, no ref to `allure__*` in silver, gold or identity),
so these cases stop at the `staging.allure__*` models.
"""

from __future__ import annotations

import json

import pytest
from two_tenants import OTHER_TENANT, SOURCE, TENANT, TENANTS, Warehouse

PROJECT = 3
LAUNCH = 7
TEST_CASE = 11
DEFECT = 13
RECORD = 17
SELECTOR = "tag:allure"
LABELS = {OTHER_TENANT: "other", TENANT: "tenant"}

# INVARIANT: each staging model maps to the column that carries the label its bronze row was written with.
LABELLED = {
    "allure__launches": "launch_name",
    "allure__test_results": "test_name",
    "allure__launch_environment": "value",
    "allure__launch_errors": "message",
    "allure__test_cases": "test_case_name",
    "allure__custom_fields": "field_name",
    "allure__categories": "category_name",
    "allure__category_matchers": "matcher_name",
    "allure__defects": "defect_name",
    "allure__defect_test_results": "status",
    "allure__test_case_custom_fields": "value",
}
INCREMENTAL = tuple(
    model for model in LABELLED if model not in {"allure__custom_fields", "allure__test_case_custom_fields"}
)


def _key(tenant: str | None, *ids: int) -> str:
    return "-".join((str(tenant), SOURCE, *map(str, ids)))


def _named(name: str) -> str:
    return json.dumps({"id": 1, "name": name})


def _streams(tenant: str | None, label: str) -> dict[str, dict[str, object]]:
    """One bronze row per Allure stream, keyed the way the connector keys it."""
    return {
        "projects": {
            "unique_key": _key(tenant, PROJECT),
            "id": PROJECT,
            "name": label,
            "allure_url": f"https://{label}.example.com",
        },
        "launches": {
            "unique_key": _key(tenant, LAUNCH),
            "id": LAUNCH,
            "projectId": PROJECT,
            "name": label,
            "tags": "[]",
        },
        "test_results": {
            "unique_key": _key(tenant, RECORD),
            "id": RECORD,
            "launchId": LAUNCH,
            "projectId": PROJECT,
            "testCaseId": TEST_CASE,
            "name": label,
            "status": "passed",
            "tags": "[]",
        },
        "launch_environment": {
            "unique_key": _key(tenant, LAUNCH, RECORD),
            "id": RECORD,
            "launch_id": LAUNCH,
            "project_id": PROJECT,
            "name": label,
            "variable": _named("browser"),
        },
        "launch_errors": {
            "unique_key": _key(tenant, RECORD),
            "id": RECORD,
            "launch_id": LAUNCH,
            "project_id": PROJECT,
            "message": label,
        },
        "test_cases": {
            "unique_key": _key(tenant, TEST_CASE),
            "id": TEST_CASE,
            "projectId": PROJECT,
            "name": label,
            "tags": "[]",
            "customFields": json.dumps([{"id": RECORD, "name": label, "customField": {"id": 5, "name": "Team"}}]),
        },
        "custom_fields": {
            "unique_key": _key(tenant, PROJECT, RECORD),
            "id": RECORD,
            "projectId": PROJECT,
            "name": label,
        },
        "categories": {"unique_key": _key(tenant, PROJECT, RECORD), "id": RECORD, "project_id": PROJECT, "name": label},
        "category_matchers": {
            "unique_key": _key(tenant, PROJECT, RECORD),
            "id": RECORD,
            "project_id": PROJECT,
            "name": label,
            "category": _named("Product defects"),
        },
        "defects": {"unique_key": _key(tenant, DEFECT), "id": DEFECT, "projectId": PROJECT, "name": label},
        "defect_test_results": {
            "unique_key": _key(tenant, DEFECT, RECORD),
            "id": RECORD,
            "defect_id": DEFECT,
            "project_id": PROJECT,
            "testCaseId": TEST_CASE,
            "status": label,
        },
    }


def _write(
    case: Warehouse, tenant: str | None, label: str, extracted: str = "2026-01-10T00:00:00", only: tuple[str, ...] = ()
) -> None:
    for stream, row in _streams(tenant, label).items():
        if not only or stream in only:
            case.insert(f"bronze_allure.{stream}", tenant, row, extracted)


def _labels(case: Warehouse, models: tuple[str, ...]) -> dict[str, dict[str, list[str]]]:
    return {
        model: {
            tenant: [str(row["label"]) for row in rows]
            for tenant, rows in case.by_tenant(
                f"SELECT insight_tenant_id, {LABELLED[model]} AS label FROM staging.{model} FINAL"
                f" WHERE insight_source_id = '{SOURCE}' ORDER BY insight_tenant_id, label"
            ).items()
        }
        for model in models
    }


def _expected(models: tuple[str, ...]) -> dict[str, dict[str, list[str]]]:
    return {model: {tenant: [LABELS[tenant]] for tenant in TENANTS} for model in models}


def _results(case: Warehouse) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT insight_tenant_id, test_name, launch_env, test_result_url FROM staging.allure__test_results FINAL"
        f" WHERE insight_source_id = '{SOURCE}' ORDER BY insight_tenant_id"
    )


def _result(label: str, env: str | None, url: str | None) -> dict[str, object]:
    env_json = json.dumps({"browser": env}, separators=(",", ":")) if env else "{}"
    page = f"https://{url}.example.com/project/{PROJECT}/test-results/{RECORD}" if url else ""
    return {"test_name": label, "launch_env": env_json, "test_result_url": page}


def test_each_tenant_reads_only_its_own_rows_in_every_allure_model(case: Warehouse) -> None:
    for tenant in TENANTS:
        _write(case, tenant, LABELS[tenant])
    case.build(SELECTOR)

    assert _labels(case, tuple(LABELLED)) == _expected(tuple(LABELLED))


def test_a_test_result_takes_the_launch_environment_and_project_url_of_its_own_tenant(case: Warehouse) -> None:
    for tenant in TENANTS:
        _write(case, tenant, LABELS[tenant])
    case.build(SELECTOR)

    assert _results(case) == {
        OTHER_TENANT: [_result("other", env="other", url="other")],
        TENANT: [_result("tenant", env="tenant", url="tenant")],
    }


def test_a_launch_environment_or_project_known_only_in_another_tenant_is_not_borrowed(case: Warehouse) -> None:
    _write(case, OTHER_TENANT, "other", only=("test_results",))
    _write(case, TENANT, "tenant", only=("test_results", "launch_environment", "projects"))
    case.build(SELECTOR)

    assert _results(case) == {
        OTHER_TENANT: [_result("other", env=None, url=None)],
        TENANT: [_result("tenant", env="tenant", url="tenant")],
    }


def test_a_tenant_still_reaches_staging_with_rows_older_than_another_tenants_watermark(case: Warehouse) -> None:
    _write(case, TENANT, "tenant", extracted="2026-01-10T00:00:00")
    case.build(SELECTOR)
    _write(case, OTHER_TENANT, "other", extracted="2026-01-05T00:00:00")
    case.build(SELECTOR)

    assert _labels(case, INCREMENTAL) == _expected(INCREMENTAL)
    assert _results(case)[OTHER_TENANT] == [_result("other", env="other", url="other")]


@pytest.mark.parametrize("tenant", [None, "", "not-a-uuid"], ids=["null", "empty", "not-uuid"])
def test_a_bronze_test_result_without_a_valid_tenant_fails_the_build(case: Warehouse, tenant: str | None) -> None:
    _write(case, TENANT, "tenant", only=("test_results",))
    _write(case, tenant, "other", only=("test_results",))

    built, log = case.build_status("allure__test_results")

    assert not built, f"a bronze test result with tenant {tenant!r} reached staging"
    assert "not a UUID" in log, log
