"""Two tenants with the same wiki source, page, account and email ids stay apart from bronze to gold."""

from __future__ import annotations

import json

import pytest
from dbt.cli.main import dbtRunner
from two_tenants import DBT, OTHER_TENANT, SOURCE, TENANT, TENANTS, Warehouse

ACCOUNT = "account-1"
EMAIL = "author@example.com"
PAGE = "page-1"
GOLD = "+wiki_metric_observations"


def _key(tenant: str | None, *parts: str) -> str:
    return "-".join((str(tenant), SOURCE, *parts))


def _confluence(
    case: Warehouse, tenant: str, edits: int, comments: int, extracted: str = "2026-01-10T00:00:00"
) -> None:
    case.insert(
        "bronze_confluence.wiki_pages",
        tenant,
        {
            "unique_key": _key(tenant, PAGE),
            "page_id": PAGE,
            "space_id": "space-1",
            "title": f"Page of {tenant}",
            "status": "current",
            "author_id": ACCOUNT,
            "last_editor_id": ACCOUNT,
            "created_at": "2026-01-02T08:00:00Z",
            "updated_at": "2026-01-02T08:00:00Z",
            "version_number": edits,
        },
        extracted,
    )
    for version in range(1, edits + 1):
        case.insert(
            "bronze_confluence.wiki_page_versions",
            tenant,
            {
                "unique_key": _key(tenant, PAGE, str(version)),
                "page_id": PAGE,
                "version_number": version,
                "author_id": ACCOUNT,
                "created_at": f"2026-01-02T{8 + 2 * version:02d}:00:00Z",
            },
            extracted,
        )
    for comment in range(comments):
        case.insert(
            "bronze_confluence.wiki_footer_comments",
            tenant,
            {
                "unique_key": _key(tenant, f"comment-{comment}"),
                "comment_id": f"comment-{comment}",
                "page_id": PAGE,
                "author_id": ACCOUNT,
                "created_at": "2026-01-02T09:00:00Z",
            },
            extracted,
        )


def _jira_user(case: Warehouse, tenant: str, email: str) -> None:
    case.insert(
        "bronze_jira.jira_user",
        tenant,
        {"unique_key": _key(tenant, ACCOUNT), "account_id": ACCOUNT, "accountId": ACCOUNT, "email": email},
    )


def _outline(case: Warehouse, tenant: str, edits: int, comments: int, extracted: str = "2026-01-10T00:00:00") -> None:
    case.insert(
        "bronze_outline.wiki_pages",
        tenant,
        {
            "unique_key": _key(tenant, PAGE),
            "page_id": PAGE,
            "space_id": "space-1",
            "title": f"Page of {tenant}",
            "status": "published",
            "author_id": ACCOUNT,
            "author_email": "",
            "created_at": "2026-01-02T08:00:00Z",
            "updated_at": "2026-01-02T08:00:00Z",
            "version_number": edits,
        },
        extracted,
    )
    for revision in range(1, edits + 1):
        case.insert(
            "bronze_outline.wiki_page_versions",
            tenant,
            {
                "unique_key": _key(tenant, PAGE, str(revision)),
                "page_id": PAGE,
                "revision_id": str(revision),
                "author_id": ACCOUNT,
                "author_email": "",
                "created_at": f"2026-01-02T{8 + 2 * revision:02d}:00:00Z",
            },
            extracted,
        )
    for comment in range(comments):
        case.insert(
            "bronze_outline.wiki_comments",
            tenant,
            {
                "unique_key": _key(tenant, f"comment-{comment}"),
                "comment_id": f"comment-{comment}",
                "page_id": PAGE,
                "author_id": ACCOUNT,
                "created_at": "2026-01-02T09:00:00Z",
            },
            extracted,
        )


def _outline_user(case: Warehouse, tenant: str, email: str) -> None:
    case.insert(
        "bronze_outline.wiki_users",
        tenant,
        {"unique_key": _key(tenant, ACCOUNT), "user_id": ACCOUNT, "name": "Example Author", "email": email},
    )


def _gold(case: Warehouse, source: str) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT o.insight_tenant_id AS insight_tenant_id, o.entity_id AS entity_id, o.measure_key AS measure_key,"
        " toInt64(o.value) AS value"
        " FROM insight.wiki_metric_observations AS o"
        f" WHERE o.entity_id IN (SELECT lower(author_email) FROM silver.class_wiki_pages FINAL WHERE source = '{source}')"
        " ORDER BY insight_tenant_id, measure_key"
    )


def _measures(edits: int, comments: int) -> list[dict[str, object]]:
    found = [
        {"entity_id": EMAIL, "measure_key": "comments", "value": comments},
        {"entity_id": EMAIL, "measure_key": "edits", "value": edits},
        {"entity_id": EMAIL, "measure_key": "pages_created", "value": 1},
        {"entity_id": EMAIL, "measure_key": "pages_edited", "value": 1},
    ]
    return [row for row in found if row["value"]]


@pytest.mark.parametrize(
    ("write", "user", "source"),
    [(_confluence, _jira_user, "confluence"), (_outline, _outline_user, "outline")],
    ids=["confluence", "outline"],
)
def test_each_tenant_reads_only_its_own_wiki_activity(case: Warehouse, write, user, source: str) -> None:
    write(case, OTHER_TENANT, edits=1, comments=1)
    write(case, TENANT, edits=3, comments=2)
    for tenant in TENANTS:
        user(case, tenant, EMAIL)
    case.build(GOLD)

    activity = case.by_tenant(
        "SELECT insight_tenant_id, author_email, total_edits FROM silver.class_wiki_activity FINAL"
        f" WHERE source = '{source}' AND insight_source_id = '{SOURCE}' ORDER BY insight_tenant_id"
    )
    engagement = case.by_tenant(
        "SELECT insight_tenant_id, page_id, total_comments FROM silver.class_wiki_engagement FINAL"
        f" WHERE source = '{source}' ORDER BY insight_tenant_id"
    )

    assert activity == {
        OTHER_TENANT: [{"author_email": EMAIL, "total_edits": 1}],
        TENANT: [{"author_email": EMAIL, "total_edits": 3}],
    }, activity
    assert engagement == {
        OTHER_TENANT: [{"page_id": PAGE, "total_comments": 1}],
        TENANT: [{"page_id": PAGE, "total_comments": 2}],
    }, engagement
    assert _gold(case, source) == {OTHER_TENANT: _measures(1, 1), TENANT: _measures(3, 2)}


@pytest.mark.parametrize(
    ("write", "user", "source"),
    [(_confluence, _jira_user, "confluence"), (_outline, _outline_user, "outline")],
    ids=["confluence", "outline"],
)
def test_an_account_email_known_only_in_another_tenant_is_not_borrowed(
    case: Warehouse, write, user, source: str
) -> None:
    write(case, OTHER_TENANT, edits=1, comments=1)
    write(case, TENANT, edits=2, comments=1)
    user(case, TENANT, EMAIL)
    case.build(GOLD)

    pages = case.by_tenant(
        "SELECT insight_tenant_id, author_email FROM silver.class_wiki_pages FINAL"
        f" WHERE source = '{source}' ORDER BY insight_tenant_id"
    )

    assert pages == {OTHER_TENANT: [{"author_email": None}], TENANT: [{"author_email": EMAIL}]}, pages
    assert _gold(case, source) == {OTHER_TENANT: [], TENANT: _measures(2, 1)}


@pytest.mark.parametrize(
    ("write", "source"), [(_confluence, "confluence"), (_outline, "outline")], ids=["confluence", "outline"]
)
def test_a_tenant_still_reaches_silver_with_rows_older_than_another_tenants_watermark(
    case: Warehouse, write, source: str
) -> None:
    write(case, TENANT, edits=1, comments=1, extracted="2026-01-10T00:00:00")
    case.build(GOLD)
    write(case, OTHER_TENANT, edits=2, comments=1, extracted="2026-01-05T00:00:00")
    case.build(GOLD)

    activity = case.rows(
        "SELECT insight_tenant_id, total_edits FROM silver.class_wiki_activity FINAL"
        f" WHERE source = '{source}' ORDER BY insight_tenant_id"
    )

    assert activity == [
        {"insight_tenant_id": OTHER_TENANT, "total_edits": 2},
        {"insight_tenant_id": TENANT, "total_edits": 1},
    ], activity


@pytest.mark.parametrize("tenant", [None, "", "not-a-uuid"], ids=["null", "empty", "not-uuid"])
@pytest.mark.parametrize(
    ("write", "source"), [(_confluence, "confluence"), (_outline, "outline")], ids=["confluence", "outline"]
)
def test_a_bronze_row_without_a_valid_tenant_fails_the_build(case: Warehouse, write, source: str, tenant) -> None:
    write(case, TENANT, edits=1, comments=1)
    write(case, tenant, edits=1, comments=1)

    built, log = case.build_status(GOLD)

    assert not built, f"{source}: a bronze row with tenant {tenant!r} reached silver"
    assert "not a UUID" in log, log


def test_class_wiki_pages_builds_within_a_memory_budget_on_many_threads(case: Warehouse) -> None:
    """Each arm is a view with three joins, read three times by the union. Without size
    statistics from an earlier run, `parallel_hash` takes a hash table per thread for each join."""
    for tenant in TENANTS:
        _confluence(case, tenant, edits=1, comments=0)
        _jira_user(case, tenant, EMAIL)
        _outline(case, tenant, edits=1, comments=0)
        _outline_user(case, tenant, EMAIL)
    case.build("+class_wiki_pages")

    compiled = dbtRunner().invoke(
        ["compile", "--project-dir", str(DBT), "--profiles-dir", str(case.profile), "--quiet", "--full-refresh"]
        + ["--select", "class_wiki_pages"]
    )
    assert compiled.success, compiled.exception
    model = json.loads((DBT / "target/manifest.json").read_text())["nodes"]["model.ingestion.class_wiki_pages"]
    settings = model["config"]["query_settings"]
    assert settings["join_algorithm"] == "hash"

    cold = {"collect_hash_table_stats_during_joins": 0, "max_threads": 8}
    rebuilt = case.client.query(model["compiled_code"], settings=settings | cold | {"max_memory_usage": 100_000_000})
    built = case.rows("SELECT unique_key FROM silver.class_wiki_pages FINAL")

    keys = sorted(row["unique_key"] for row in rebuilt.named_results())
    assert keys, "the case built no page"
    assert keys == sorted(row["unique_key"] for row in built)
