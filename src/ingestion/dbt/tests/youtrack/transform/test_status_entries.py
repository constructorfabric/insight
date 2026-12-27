import json

import pytest

from conftest import SOURCE, TENANT, Warehouse

DAY_MS = 86_400_000
FIRST_EVENT_MS = 1767312000000
CREATED_MS = FIRST_EVENT_MS - DAY_MS

OPEN = {"id": "state-open", "name": "Open", "$type": "StateBundleElement"}
PROGRESS = {"id": "state-progress", "name": "In Progress", "$type": "StateBundleElement"}
MERGED = {"id": "state-merged", "name": "Merged", "$type": "StateBundleElement"}
FIRST_USER = {"id": "user-1", "fullName": "Example User", "$type": "User"}
SECOND_USER = {"id": "user-2", "fullName": "Second User", "$type": "User"}


def state_change(
    case: Warehouse,
    event_id: str,
    before: dict[str, str | bool],
    after: dict[str, str | bool],
    day: int,
    status_field: str = "field-state",
) -> None:
    case.insert(
        "youtrack_activities",
        {
            "id": event_id,
            "unique_key": TENANT + "-" + SOURCE + "-" + event_id,
            "_type": "CustomFieldActivityItem",
            "timestamp": str(FIRST_EVENT_MS + day * DAY_MS),
            "author_id": "user-1",
            "field_json": json.dumps({"id": "filter-state", "customField": {"id": status_field}, "name": "State"}),
            "target_json": '{"id":"issue-1","idReadable":"EX-1","$type":"Issue"}',
            "removed_json": json.dumps([before]),
            "added_json": json.dumps([after]),
            "activity_json": "{}",
        },
    )


def status_values(
    case: Warehouse,
    status_field: str,
    values: tuple[dict[str, str | bool], ...] = (OPEN, PROGRESS, MERGED),
    is_resolved: bool = False,
) -> None:
    for value in values:
        case.insert(
            "youtrack_field_values",
            {
                "unique_key": f"synthetic-{status_field}-{value['id']}",
                "project_id": "project-1",
                "field_id": status_field,
                "field_type_id": "state[1]",
                "bundle_id": "bundle-" + status_field,
                "values_json": json.dumps({"collection": "values", "value": {**value, "isResolved": is_resolved}}),
            },
        )


def bind_roles(case: Warehouse, status_field: str) -> None:
    case.client.command(f"""INSERT INTO config.task_field_roles
        (insight_tenant_id, insight_source_id, data_source, field_id, valid_from, recorded_at, role)
        VALUES ('{TENANT}', '{SOURCE}', 'youtrack', 'field-1', toDateTime64(0, 3), now64(3), 'assignee'),
               ('{TENANT}', '{SOURCE}', 'youtrack', '{status_field}', toDateTime64(0, 3), now64(3), 'status')""")


def state_field(status_field: str, value: dict[str, str | bool]) -> dict[str, object]:
    return {
        "id": "issue-state",
        "name": "State",
        "$type": "StateIssueCustomField",
        "projectCustomField": {"field": {"id": status_field}},
        "value": value,
    }


def build_entries(case: Warehouse) -> None:
    case.build()
    case.build("class_task_field_history class_task_users class_task_statuses class_task_issuetypes")
    case.build("task_issue_state task_status_entries")


def user(case: Warehouse, user_id: str, email: str, name: str) -> None:
    case.insert(
        "youtrack_users",
        {
            "unique_key": "synthetic-" + user_id,
            "id": user_id,
            "email": email,
            "fullName": name,
            "banned": False,
            "isAnonymized": False,
        },
    )


def test_each_entry_into_a_status_carries_the_assignee_of_that_moment(case: Warehouse) -> None:
    bind_roles(case, "field-state")
    status_values(case, "field-state")
    case.issue(SECOND_USER, "SingleUserIssueCustomField", extra_fields=[state_field("field-state", MERGED)])
    user(case, "user-1", "user@example.com", "Example User")
    user(case, "user-2", "second@example.com", "Second User")
    case.event("assign", None, FIRST_USER, at=CREATED_MS)
    state_change(case, "to-progress", OPEN, PROGRESS, day=0)
    state_change(case, "to-merged", PROGRESS, MERGED, day=1)
    state_change(case, "back-to-progress", MERGED, PROGRESS, day=2)
    case.event("reassign", FIRST_USER, SECOND_USER, at=FIRST_EVENT_MS + 3 * DAY_MS)
    state_change(case, "merged-again", PROGRESS, MERGED, day=4)

    build_entries(case)

    rows = list(
        case.rows("""
            SELECT status_name, event_kind, entity_id, project_key, id_readable
            FROM insight.task_status_entries
            ORDER BY event_order""")
    )
    assert rows == [
        {"status_name": "Open", "event_kind": "synthetic_initial", "entity_id": "",
         "project_key": "EX", "id_readable": "EX-1"},
        {"status_name": "In Progress", "event_kind": "changelog", "entity_id": "user@example.com",
         "project_key": "EX", "id_readable": "EX-1"},
        {"status_name": "Merged", "event_kind": "changelog", "entity_id": "user@example.com",
         "project_key": "EX", "id_readable": "EX-1"},
        {"status_name": "In Progress", "event_kind": "changelog", "entity_id": "user@example.com",
         "project_key": "EX", "id_readable": "EX-1"},
        {"status_name": "Merged", "event_kind": "changelog", "entity_id": "second@example.com",
         "project_key": "EX", "id_readable": "EX-1"},
    ], f"should list each status entry with the assignee of its moment: {rows!r}"


def test_the_initial_status_entry_carries_the_initial_assignee_whatever_the_field_ids_sort_as(
    case: Warehouse,
) -> None:
    # "a-state" sorts before "field-1", so the initial status marker ranks before the initial assignee.
    bind_roles(case, "a-state")
    status_values(case, "a-state")
    case.issue(SECOND_USER, "SingleUserIssueCustomField", extra_fields=[state_field("a-state", PROGRESS)])
    user(case, "user-1", "user@example.com", "Example User")
    user(case, "user-2", "second@example.com", "Second User")
    case.event("reassign", FIRST_USER, SECOND_USER, at=CREATED_MS)
    state_change(case, "to-progress", OPEN, PROGRESS, day=0, status_field="a-state")

    build_entries(case)

    rows = list(
        case.rows("""
            SELECT status_name, event_kind, entity_id
            FROM insight.task_status_entries
            ORDER BY event_order""")
    )
    assert rows == [
        {"status_name": "Open", "event_kind": "synthetic_initial", "entity_id": "user@example.com"},
        {"status_name": "In Progress", "event_kind": "changelog", "entity_id": "second@example.com"},
    ], f"should give the initial status entry the initial assignee: {rows!r}"


@pytest.mark.parametrize(("is_resolved", "category"), [(False, "undefined"), (True, "done")])
def test_a_status_only_the_history_shows_gets_one_name_and_the_category_of_its_snapshot_flag(
    case: Warehouse, is_resolved: bool, category: str
) -> None:
    renamed = {**MERGED, "name": "Ready"}
    current = {**MERGED, "isResolved": is_resolved}
    bind_roles(case, "field-state")
    status_values(case, "field-state", values=(OPEN, PROGRESS))
    case.issue(FIRST_USER, "SingleUserIssueCustomField", extra_fields=[state_field("field-state", current)])
    user(case, "user-1", "user@example.com", "Example User")
    case.event("assign", None, FIRST_USER, at=CREATED_MS)
    state_change(case, "to-progress", OPEN, PROGRESS, day=0)
    state_change(case, "to-ready", PROGRESS, renamed, day=1)
    state_change(case, "back-to-progress", renamed, PROGRESS, day=2)
    state_change(case, "to-merged", PROGRESS, current, day=3)

    build_entries(case)

    statuses = list(
        case.rows("""
            SELECT status_id, status_name, status_category
            FROM silver.class_task_statuses FINAL
            ORDER BY status_id""")
    )
    assert {"status_id": "state-merged", "status_name": "Merged", "status_category": category} in statuses, (
        f"should list a status only the history shows, with its latest name and {category}: {statuses!r}"
    )
    entries = list(
        case.rows("""
            SELECT status_id, status_name, status_category
            FROM insight.task_status_entries
            WHERE status_id = 'state-merged'
            ORDER BY event_order""")
    )
    assert entries == [
        {"status_id": "state-merged", "status_name": "Merged", "status_category": category},
        {"status_id": "state-merged", "status_name": "Merged", "status_category": category},
    ], f"should give each entry into that status one name and {category}: {entries!r}"
