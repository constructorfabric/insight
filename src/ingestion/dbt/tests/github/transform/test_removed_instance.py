"""A commit e-mail stays with a GitHub instance that still runs when reconcile removes another one."""

from __future__ import annotations

import pytest
from conftest import OTHER_TENANT, SOURCE, TENANT, Warehouse

SECOND = "synthetic-github-second"
SHARED = "shared@example.com"


def _commit(case: Warehouse, source: str) -> None:
    case.insert(
        "commits",
        TENANT,
        {
            "unique_key": f"{TENANT}-{source}-sha",
            "insight_source_id": source,
            "repository": "example-org/example-repo",
            "sha": "sha",
            "authored_date": "2026-01-02T00:00:00Z",
            "author_name": "Example Author",
            "author_email": SHARED,
        },
        "2026-01-10T00:00:00",
    )


def _account(case: Warehouse, source: str) -> None:
    case.insert(
        "commit_authors",
        TENANT,
        {
            "unique_key": f"{TENANT}-{source}-{SHARED}",
            "insight_source_id": source,
            "repo_full_name": "example-org/example-repo",
            "author_email": SHARED,
            "author_login": "example-login",
            "author_id": 101,
            "collected_at": "2026-01-10T00:00:00Z",
        },
        "2026-01-10T00:00:00",
    )


def _remove(case: Warehouse, source: str, tenant: str = TENANT) -> None:
    case.client.command(
        "INSERT INTO ingestion_history.connector_removals"
        " VALUES ({tenant:String}, 'github', {source:String}, true, now64(3), NULL, 1)",
        parameters={"tenant": tenant, "source": source},
    )


def _unowned(case: Warehouse) -> list[dict[str, object]]:
    case.build("+github__unowned_commit_emails")
    return case.rows("SELECT email, insight_source_id FROM staging.github__unowned_commit_emails")


@pytest.mark.parametrize(("removed", "running"), [(SOURCE, SECOND), (SECOND, SOURCE)])
def test_an_address_of_two_instances_is_published_under_the_one_that_still_runs(
    case: Warehouse, removed: str, running: str
) -> None:
    _commit(case, removed)
    _commit(case, running)
    _remove(case, removed)

    assert _unowned(case) == [{"email": SHARED, "insight_source_id": running}]


def test_an_account_of_a_removed_instance_does_not_claim_the_address_of_another_one(case: Warehouse) -> None:
    _account(case, SECOND)
    _commit(case, SOURCE)
    _remove(case, SECOND, tenant=OTHER_TENANT)
    assert _unowned(case) == [], "an account of an instance that runs claims the address"

    _remove(case, SECOND)

    assert _unowned(case) == [{"email": SHARED, "insight_source_id": SOURCE}]
