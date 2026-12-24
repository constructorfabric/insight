"""Two tenants with the same bronze ids stay apart in the silver unions, the identity layer and gold."""

from __future__ import annotations

from collections import Counter
from collections.abc import Mapping

import pytest
from conftest import Builds
from scenario import DATABASES, TENANT_FREE, Ignored, Snapshot
from two_tenants import OTHER_TENANT, TENANT

# INVARIANT: these keep the time of the build that first saw the record. A tenant added to a
# built warehouse is first seen by another build than its baseline's.
ACROSS_BUILDS_IGNORED: Ignored = {
    "silver.class_task_field_history": frozenset({"unique_key", "event_id", "event_at", "event_order"}),
    "identity.identity_inputs": frozenset({"unique_key"}),
}

#: Relations the seed writes no bronze for, so they stay empty and their comparison proves nothing.
UNSEEDED = frozenset(
    {
        "insight.git_derived_commits",
        "insight.git_merge_results",
        "insight.git_review_events",
        "insight.git_superseded_file_changes",
        "silver.class_ai_credit_usage",
        "silver.class_collab_calendar_activity",
        "silver.class_collab_document_activity",
        "silver.class_crm_field_history",
        "silver.class_crm_pipeline_stages",
        "silver.class_crm_teams",
        "silver.class_crm_tickets",
        "silver.class_git_item_events",
        "silver.class_git_pr_review_events",
        "silver.class_git_pull_requests_comments",
        "silver.class_git_pull_requests_reviewers",
        "silver.class_hr_events",
        "silver.class_support_group_memberships",
        "silver.class_support_groups",
        "silver.class_support_ticket_field_history",
        "silver.class_task_comments",
        "silver.class_task_field_current_text",
        "silver.class_task_field_text",
        "silver.class_task_links",
        "silver.class_task_references",
        "silver.class_task_sprints",
        "silver.fct_git_review",
    }
)


def _differences(
    snapshot: Snapshot,
    expected: Mapping[str, Counter[tuple[str, ...]]],
    found: Mapping[str, Counter[tuple[str, ...]]],
    ignore: Ignored = None,
) -> dict[str, dict[str, object]]:
    """Per relation: how many rows are missing and extra, and the columns where the first pair differs."""
    differences = {}
    for relation in sorted(expected.keys() | found.keys()):
        missing = expected.get(relation, Counter()) - found.get(relation, Counter())
        extra = found.get(relation, Counter()) - expected.get(relation, Counter())
        if not missing and not extra:
            continue
        columns = snapshot.compared_columns(relation, ignore=ignore)
        first_missing = min(missing, default=())
        first_extra = min(extra, default=())
        differences[relation] = {
            "missing": missing.total(),
            "extra": extra.total(),
            "columns": {
                column: (want, got)
                for column, want, got in zip(columns, first_missing, first_extra, strict=False)
                if want != got
            },
        }
    return differences


def _layer(snapshot: dict[str, Counter[tuple[str, ...]]], database: str) -> dict[str, Counter[tuple[str, ...]]]:
    return {relation: rows for relation, rows in snapshot.items() if relation.startswith(f"{database}.")}


def test_every_relation_has_a_tenant_column(builds: Builds) -> None:
    assert builds.rebuilt.untenanted == TENANT_FREE


def test_the_seed_fills_every_relation_but_the_unseeded_ones(builds: Builds) -> None:
    alone = builds.alone[TENANT].of(TENANT)

    empty = {relation for relation, rows in alone.items() if not rows}

    assert sorted(empty - UNSEEDED) == [], "the seed no longer fills these relations"
    assert sorted(UNSEEDED - empty) == [], "the seed fills these relations now: remove them from UNSEEDED"
    assert builds.alone[TENANT].of(OTHER_TENANT) == {relation: Counter() for relation in alone}


def test_the_clone_leaves_out_rows_so_the_tenants_differ(builds: Builds) -> None:
    first = builds.alone[TENANT].of(TENANT)
    other = builds.alone[OTHER_TENANT].of(OTHER_TENANT)

    smaller = [relation for relation in first if other[relation].total() < first[relation].total()]

    assert smaller, "the second tenant's bronze is a full copy, so a tenant-free join reads equal rows"
    assert builds.alone[OTHER_TENANT].of(TENANT) == {relation: Counter() for relation in other}


@pytest.mark.parametrize("database", DATABASES)
@pytest.mark.parametrize("build", ["added", "rebuilt"])
@pytest.mark.parametrize("tenant", [TENANT, OTHER_TENANT])
def test_together_each_tenant_has_exactly_the_rows_it_has_alone(
    builds: Builds, tenant: str, build: str, database: str
) -> None:
    together: Snapshot = getattr(builds, build)

    differences = _differences(
        together,
        _layer(builds.alone[tenant].of(tenant, ignore=ACROSS_BUILDS_IGNORED), database),
        _layer(together.of(tenant, ignore=ACROSS_BUILDS_IGNORED), database),
        ACROSS_BUILDS_IGNORED,
    )

    assert not differences, differences
