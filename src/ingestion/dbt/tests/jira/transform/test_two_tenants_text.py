"""Two tenants that share a source id, an issue id, a long-text field and a body
keep their own rows in the text classes.

A body is addressed by a hash of its content, so the same body under two
tenants hashes to one `text_id`; the tenant that leads every key and join is
what keeps the two apart.
"""

from __future__ import annotations

import json
from typing import Any

from batch import case
from conftest import Scenario
from helpers import OTHER_TENANT, TENANT_ID, as_other_tenant, event, field, issue, item

ISSUE_ID = "1001"
OLD_BODY = "Old synthetic body " * 20
SHARED_BODY = "Shared synthetic body " * 20
CLASSES = ("class_task_field_history", "class_task_field_text", "class_task_field_current_text")
DESCRIPTION = field("description", name="Description", schema_type="string")


def _document(text: str) -> dict[str, Any]:
    return {
        "type": "doc",
        "version": 1,
        "content": [{"type": "paragraph", "content": [{"type": "text", "text": text}]}],
    }


MINE = _document("Synthetic document of this tenant " * 10)
THEIRS = _document("Synthetic document of the other tenant " * 10)


def _description_change() -> dict[str, Any]:
    return event(
        "TST-1",
        101,
        "2026-01-06T10:00:00",
        [item("description", frm_str=OLD_BODY, to_str=SHARED_BODY)],
        jira_id=ISSUE_ID,
    )


# The classes are built with the journal, so each scenario reads them under its own source.
one_body_under_two_tenants = case(
    selector=f"+jira__task_field_current_text {' '.join(CLASSES)}",
    fields=[DESCRIPTION, *as_other_tenant([DESCRIPTION])],
    issues=[
        issue("TST-1", fields={"description": MINE}, jira_id=ISSUE_ID),
        *as_other_tenant([issue("TST-1", fields={"description": THEIRS}, jira_id=ISSUE_ID)]),
    ],
    events=[_description_change(), *as_other_tenant([_description_change()])],
)


@one_body_under_two_tenants
def test_the_same_body_is_stored_once_per_tenant(scenario: Scenario) -> None:
    rows = scenario.warehouse.rows(
        "SELECT insight_tenant_id, text_id, unique_key FROM silver.class_task_field_text FINAL"
        " WHERE insight_source_id = {src:String} AND content = {body:String} ORDER BY insight_tenant_id",
        {"src": scenario.source, "body": SHARED_BODY},
    )

    assert [r["insight_tenant_id"] for r in rows] == [TENANT_ID, OTHER_TENANT], rows
    assert len({r["text_id"] for r in rows}) == 1, f"one body should hash to one text_id: {rows}"
    assert all(r["unique_key"].startswith(f"{r['insight_tenant_id']}-{scenario.source}-jira-") for r in rows), rows


@one_body_under_two_tenants
def test_each_tenants_current_body_resolves_to_its_own_document(scenario: Scenario) -> None:
    rows = scenario.warehouse.rows(
        "SELECT c.insight_tenant_id AS insight_tenant_id, t.content AS content"
        " FROM silver.class_task_field_current_text AS c FINAL"
        " INNER JOIN silver.class_task_field_text AS t FINAL"
        "         ON t.insight_tenant_id = c.insight_tenant_id"
        "        AND t.insight_source_id = c.insight_source_id"
        "        AND t.data_source = c.data_source"
        "        AND t.text_id = c.text_id"
        " WHERE c.insight_source_id = {src:String} AND c.issue_id = {issue:String} AND c.field_id = 'description'"
        " ORDER BY c.insight_tenant_id",
        {"src": scenario.source, "issue": ISSUE_ID},
    )

    assert [(r["insight_tenant_id"], json.loads(r["content"])) for r in rows] == [
        (TENANT_ID, MINE),
        (OTHER_TENANT, THEIRS),
    ]


@one_body_under_two_tenants
def test_every_history_reference_resolves_within_its_own_tenant(scenario: Scenario) -> None:
    """`assert_text_refs_resolve`, scoped to this source: the class tables outlive the module."""
    refs = scenario.warehouse.rows(
        "SELECT h.insight_tenant_id AS insight_tenant_id, h.event_kind AS event_kind, t.content AS content"
        " FROM silver.class_task_field_history AS h FINAL"
        " ARRAY JOIN h.value_ids AS ref"
        " LEFT JOIN silver.class_task_field_text AS t FINAL"
        "        ON t.insight_tenant_id = h.insight_tenant_id"
        "       AND t.insight_source_id = h.insight_source_id"
        "       AND t.data_source = h.data_source"
        "       AND t.text_id = ref"
        " WHERE h.insight_source_id = {src:String} AND h.value_id_type = 'text_ref'"
        " ORDER BY h.insight_tenant_id, h.event_order",
        {"src": scenario.source},
    )

    assert [(r["insight_tenant_id"], r["event_kind"], r["content"]) for r in refs] == [
        (tenant, kind, body)
        for tenant in (TENANT_ID, OTHER_TENANT)
        for kind, body in (("synthetic_initial", OLD_BODY), ("changelog", SHARED_BODY))
    ]
