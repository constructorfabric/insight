"""Queries the git two-tenant cases share: one tenant's silver rows and gold measures."""

from __future__ import annotations

from two_tenants import SOURCE, Warehouse

EMAIL = "author@example.com"
GOLD = "+git_metric_observations"
MEASURES = ("commit_count", "lines_added", "pr_merged", "pr_commit_count")
WATERMARK_LEAK = "tenant leak #4486: identity_inputs_from_history keeps one watermark per table"


def key(tenant: str | None, *parts: object) -> str:
    """A bronze unique_key the way the git connectors build it: tenant, source, native ids."""
    return ":".join((str(tenant), SOURCE, *map(str, parts)))


def commits(case: Warehouse, data_source: str) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT insight_tenant_id, commit_hash, toInt64(lines_added) AS lines_added"
        f" FROM silver.class_git_commits FINAL WHERE data_source = '{data_source}'"
        f" AND insight_source_id = '{SOURCE}' AND is_merge_commit = 0 ORDER BY insight_tenant_id, commit_hash"
    )


def pull_requests(case: Warehouse, data_source: str) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT insight_tenant_id, pr_number, title, state, author_email, merge_commit_hash"
        f" FROM silver.class_git_pull_requests FINAL WHERE data_source = '{data_source}'"
        f" AND insight_source_id = '{SOURCE}' ORDER BY insight_tenant_id, pr_number"
    )


def measures(
    case: Warehouse, keys: tuple[str, ...] = MEASURES, entity: str = EMAIL
) -> dict[str, list[dict[str, object]]]:
    """Each tenant's gold total per measure for one entity."""
    wanted = ", ".join(f"'{measure}'" for measure in keys)
    return case.by_tenant(
        "SELECT insight_tenant_id, measure_key, toInt64(sum(value)) AS value FROM insight.git_metric_observations"
        f" WHERE entity_id = '{entity}' AND measure_key IN ({wanted})"
        " GROUP BY insight_tenant_id, measure_key ORDER BY insight_tenant_id, measure_key"
    )


def expected(**values: int) -> list[dict[str, object]]:
    return [{"measure_key": measure, "value": value} for measure, value in sorted(values.items())]


def ci_measures(case: Warehouse) -> dict[str, list[dict[str, object]]]:
    """Each tenant's gold CI run totals, and how many of those runs name a commit the tenant collected."""
    return case.by_tenant(
        "SELECT insight_tenant_id, measure_key, toInt64(sum(value)) AS value FROM insight.ci_metric_observations"
        " WHERE measure_key IN ('runs', 'runs_matched_commit')"
        " GROUP BY insight_tenant_id, measure_key ORDER BY insight_tenant_id, measure_key"
    )
