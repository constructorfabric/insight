"""`assert_text_refs_resolve` where no connected tracker keeps long-text bodies.

GitHub feeds the task field history only. Without Jira or YouTrack no producer
builds the two long-text classes, so their tables do not exist.
"""

from __future__ import annotations

import pytest
from conftest import DBT, SOURCE, TENANT, Warehouse
from dbt.cli.main import dbtRunner

CHECK = "assert_text_refs_resolve"
HISTORY = "class_task_field_history"


def _check_status(case: Warehouse) -> tuple[str, str | None]:
    result = dbtRunner().invoke(
        ["test", "--project-dir", str(DBT), "--profiles-dir", str(case.profile), "--quiet", "--select", CHECK]
    )
    assert result.result is not None, f"dbt test did not run: {result.exception}"
    [outcome] = [r for r in result.result.results if r.node.resource_type == "test"]
    return str(outcome.status), outcome.message


@pytest.fixture
def github_only(case: Warehouse) -> Warehouse:
    for table in (HISTORY, "class_task_field_text", "class_task_field_current_text"):
        case.client.command(f"DROP TABLE IF EXISTS silver.{table}")
    case.insert(
        "issues",
        TENANT,
        {
            "unique_key": f"{TENANT}-{SOURCE}-example-org/example-repo-issue-7001",
            "id": 7001,
            "number": 1,
            "repo_full_name": "example-org/example-repo",
            "title": "Example issue",
            "author_login": "example-user",
            "author_id": 101,
            "created_at": "2026-01-02T09:00:00Z",
        },
        "2026-01-10T00:00:00",
    )
    case.build("+github__task_field_history")
    case.build(HISTORY)
    assert case.rows(f"SELECT 1 FROM silver.{HISTORY} LIMIT 1")
    return case


def test_the_check_passes_without_the_long_text_classes(github_only: Warehouse) -> None:
    status, message = _check_status(github_only)

    assert status == "pass", message


def test_a_text_reference_without_the_body_class_is_reported(github_only: Warehouse) -> None:
    github_only.client.command(
        f"INSERT INTO silver.{HISTORY}"
        " SELECT * REPLACE ('synthetic-text-ref' AS unique_key, 'text_ref' AS value_id_type,"
        " ['synthetic-text-id'] AS value_ids, ['Example'] AS value_displays)"
        f" FROM silver.{HISTORY} WHERE insight_tenant_id = '{TENANT}' LIMIT 1"
    )

    status, message = _check_status(github_only)

    assert status == "warn", message
    findings = github_only.rows(f"SELECT text_id, finding FROM dbt_test__audit.{CHECK}")
    assert findings == [{"text_id": "synthetic-text-id", "finding": "no stored body"}]


def test_a_current_body_reference_is_reported_when_both_classes_exist(github_only: Warehouse) -> None:
    key = "insight_tenant_id, insight_source_id, data_source"
    for table, columns in {
        "class_task_field_current_text": f"{key}, issue_id, field_id, 'synthetic-text-id' AS text_id",
        "class_task_field_text": f"{key}, 'other-text-id' AS text_id, 'Example' AS content",
    }.items():
        github_only.client.command(
            f"CREATE TABLE silver.{table} ENGINE = ReplacingMergeTree ORDER BY text_id"
            f" AS SELECT {columns} FROM silver.{HISTORY} LIMIT 1"
        )

    status, message = _check_status(github_only)

    assert status == "warn", message
    findings = github_only.rows(f"SELECT event_id, text_id, finding FROM dbt_test__audit.{CHECK}")
    assert findings == [{"event_id": "current", "text_id": "synthetic-text-id", "finding": "no stored body"}]
