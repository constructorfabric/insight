"""Comment and worklog lifecycle events stay with their own tenant's issue.

Comment and worklog ids are unique only inside one Jira site, so two tenants can
hold the same id on different issues, and the same issue id with different
entities on it. Each event carries the tenant of the issue it lands on.
"""

from __future__ import annotations

from collections.abc import Callable
from typing import Any

import pytest
from batch import case
from conftest import LIFECYCLE_SELECTOR, Scenario
from helpers import OTHER_TENANT, TENANT_ID, as_other_tenant, comment, issue, worklog

SAME_INSTANT = "2026-01-06T10:00:00.000+0000"

# The rank among one issue's lifecycle events of one millisecond is the low
# digits of `event_order` (`task_event_order`).
COMMENT_EVENTS_SQL = (
    "SELECT insight_tenant_id, issue_id, id_readable, value_ids[1] AS entity_id, author_id, delta_action,"
    " toUInt32(event_order % 100000) AS same_instant_rank"
    " FROM staging.jira__comment_lifecycle_events FINAL WHERE insight_source_id = {src:String}"
)
WORKLOG_EVENTS_SQL = (
    "SELECT insight_tenant_id, issue_id, id_readable, value_ids[1] AS entity_id, author_id, delta_action,"
    " toUInt32(event_order % 100000) AS same_instant_rank"
    " FROM staging.jira__worklog_lifecycle_events FINAL WHERE insight_source_id = {src:String}"
)


def _worklog(key: str, worklog_id: int, *, jira_id: str, updated: str, author: str) -> dict[str, Any]:
    return worklog(worklog_id, jira_id=jira_id, key=key, started=updated, author=author)


EVENTS_SQL = {"comment": COMMENT_EVENTS_SQL, "worklog": WORKLOG_EVENTS_SQL}


def _entities(build: Callable[..., dict[str, Any]]) -> list[dict[str, Any]]:
    return [
        build("TST-1", 501, jira_id="1001", updated=SAME_INSTANT, author="author-mine"),
        build("TST-2", 503, jira_id="2002", updated=SAME_INSTANT, author="author-mine"),
        *as_other_tenant(
            [
                build("OTH-7", 501, jira_id="2002", updated=SAME_INSTANT, author="author-theirs"),
                build("OTH-7", 502, jira_id="2002", updated=SAME_INSTANT, author="author-theirs"),
            ]
        ),
    ]


# The two streams land in tables of their own, so one scenario holds both.
@case(
    selector=LIFECYCLE_SELECTOR,
    fields=[],
    issues=[
        issue("TST-1", jira_id="1001"),
        issue("TST-2", jira_id="2002"),
        *as_other_tenant([issue("OTH-7", jira_id="2002")]),
    ],
    comments=_entities(comment),
    worklogs=_entities(_worklog),
)
@pytest.mark.parametrize("entity", sorted(EVENTS_SQL))
def test_each_event_lands_on_its_own_tenants_issue_ranked_among_its_own_tenants_events(
    scenario: Scenario, entity: str
) -> None:
    """Entity 501 sits on issue 1001 in one tenant and on 2002 in the other.
    Issue 2002 holds 503 in the first tenant and 501 and 502 in the second, all
    at one millisecond: ranked together, 503 would come third."""
    rows = scenario.warehouse.rows(EVENTS_SQL[entity], {"src": scenario.source})

    assert sorted(
        (
            r["insight_tenant_id"],
            r["issue_id"],
            r["id_readable"],
            r["entity_id"],
            r["author_id"],
            r["delta_action"],
            r["same_instant_rank"],
        )
        for r in rows
    ) == [
        (TENANT_ID, "1001", "TST-1", "501", "author-mine", "add", 0),
        (TENANT_ID, "2002", "TST-2", "503", "author-mine", "add", 0),
        (OTHER_TENANT, "2002", "OTH-7", "501", "author-theirs", "add", 0),
        (OTHER_TENANT, "2002", "OTH-7", "502", "author-theirs", "add", 1),
    ], f"should keep each tenant's {entity} events apart"
