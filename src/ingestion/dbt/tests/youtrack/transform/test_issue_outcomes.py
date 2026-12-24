import json
from uuid import UUID

import pytest
from conftest import SOURCE, TENANT, Warehouse
from test_status_entries import bind_roles, state_field, status_values

MINUTE_MS = 60_000
DAY_MS = 86_400_000
CREATED_MS = 1767225600000
START_MS = CREATED_MS + DAY_MS
FIFTEEN_DAYS = 15 * 24 * 60
OBSERVED = "2026-03-01T00:00:00"

OPEN = {"id": "state-open", "name": "Alpha", "isResolved": False, "$type": "StateBundleElement"}
PROGRESS = {"id": "state-progress", "name": "Beta", "isResolved": False, "$type": "StateBundleElement"}
VERIFY = {"id": "state-verify", "name": "Gamma", "isResolved": False, "$type": "StateBundleElement"}
DONE = {"id": "state-done", "name": "Delta", "isResolved": True, "$type": "StateBundleElement"}
REJECTED = {"id": "state-rejected", "name": "Epsilon", "isResolved": True, "$type": "StateBundleElement"}

DEV = "user-dev"
TESTER = "user-tester"
ROBOT = "user-robot"
EXCLUDED_PERSON = "ffffffff-ffff-ffff-ffff-ffffffffffff"

State = dict[str, str | bool]
Step = tuple[float, State, str]


@pytest.fixture
def tracker(case: Warehouse) -> Warehouse:
    case.client.command("TRUNCATE TABLE IF EXISTS identity.identity_persons")
    bind_roles(case, "field-state")
    status_values(case, "field-state", values=(OPEN, PROGRESS, VERIFY))
    status_values(case, "field-state", values=(DONE, REJECTED), is_resolved=True)
    # INVARIANT: the staging models derive the first value of a field only for
    # an issue created after the activity feed starts.
    activity(case, "issue-earlier", "feed-start", "field-1", None, account(DEV), -24 * 60, DEV)
    return case


def name_status_kind(case: Warehouse, state: State, kind: str, *, second: int = 0, is_deleted: int = 0) -> None:
    case.client.command(f"""INSERT INTO config.field_value_map
        (insight_tenant_id, insight_source_id, data_source, field, source_key, valid_from, recorded_at,
         target_value, display_name, is_deleted)
        VALUES ('{TENANT}', '{SOURCE}', 'youtrack', 'status_kind', '{state["id"]}', toDateTime64(0, 3),
                toDateTime64({second}, 3), '{kind}', '{state["name"]}', {is_deleted})""")


def name_default_status_kind(case: Warehouse, kind: str, *, second: int = 0) -> None:
    case.client.command(f"""INSERT INTO config.field_value_defaults
        (insight_tenant_id, insight_source_id, field, valid_from, recorded_at, default_value)
        VALUES ('{TENANT}', '{SOURCE}', 'status_kind', toDateTime64(0, 3), toDateTime64({second}, 3),
                '{kind}')""")


def name_status_kinds(case: Warehouse) -> None:
    name_status_kind(case, REJECTED, "cancelled")
    name_status_kind(case, VERIFY, "verification")


def exclude_account(case: Warehouse, account_id: str, *, source: str = SOURCE) -> None:
    case.client.command(f"""INSERT INTO identity.identity_persons
        (id, value_type, insight_source_type, insight_source_id, insight_tenant_id, value_id, value_effective,
         person_id, author_person_id, created_at, _synced_at)
        SELECT 1, 'id', 'youtrack', toUUID(UUIDNumToString(sipHash128('{source}'))), toUUID('{TENANT}'),
               '{account_id}', '{account_id}', toUUID('{EXCLUDED_PERSON}'), toUUID('{UUID(int=0)}'),
               now64(6), now64(3)""")


def activity(
    case: Warehouse, issue: str, event_id: str, field_id: str, before: object, after: object, at: float, author: str
) -> None:
    case.insert(
        "youtrack_activities",
        {
            "id": event_id,
            "unique_key": f"{TENANT}-{SOURCE}-{event_id}",
            "_type": "CustomFieldActivityItem",
            "timestamp": str(START_MS + int(at * MINUTE_MS)),
            "author_id": author,
            "field_json": json.dumps({"id": "filter", "customField": {"id": field_id}, "name": "Synthetic"}),
            "target_json": json.dumps({"id": issue, "idReadable": readable(issue), "$type": "Issue"}),
            "removed_json": json.dumps(before),
            "added_json": json.dumps(after),
            "activity_json": "{}",
        },
        OBSERVED,
    )


def readable(issue: str) -> str:
    return issue.replace("issue", "EX")


def account(user_id: str) -> dict[str, str]:
    return {"id": user_id, "fullName": user_id, "$type": "User"}


def issue(case: Warehouse, *steps: Step, issue_id: str = "issue-1", assignee: str | None = DEV) -> None:
    """An issue created in OPEN that takes each step (minute, state, author) in turn."""
    before = OPEN
    for number, (minute, state, author) in enumerate(steps):
        activity(case, issue_id, f"{issue_id}-{number}", "field-state", [before], [state], minute, author)
        before = state
    case.insert(
        "youtrack_issues",
        {
            "id": issue_id,
            "idReadable": readable(issue_id),
            "created": CREATED_MS,
            "unique_key": f"{TENANT}-{SOURCE}-{issue_id}",
            "reporter_id": TESTER,
            "project_id": "project-1",
            "custom_fields_json": json.dumps(
                [
                    {
                        "id": "issue-assignee",
                        "name": "Synthetic assignee",
                        "$type": "SingleUserIssueCustomField",
                        "projectCustomField": {"id": "project-assignee", "field": {"id": "field-1"}},
                        "value": account(assignee) if assignee else None,
                    },
                    state_field("field-state", before),
                ]
            ),
            "issue_json": json.dumps({"summary": "Synthetic issue", "description": "", "links": []}),
        },
        OBSERVED,
    )


def build(case: Warehouse) -> None:
    case.build()
    case.build("class_task_field_history class_task_users class_task_statuses class_task_issuetypes account_assignment")
    case.build("task_issue_state task_status_entries task_issue_outcomes")


def outcomes(case: Warehouse) -> list[tuple[str, int, str, bool]]:
    """Each outcome as (stage, minute, assignee, returned), oldest first."""
    build(case)
    return [
        (row["stage"], row["minute"], row["account_id"], bool(row["is_returned"]))
        for row in case.rows(f"""
            SELECT stage, account_id, is_returned,
                   intDiv(toUnixTimestamp64Milli(toDateTime64(outcome_at, 3)) - {START_MS}, {MINUTE_MS}) AS minute
            FROM insight.task_issue_outcomes
            ORDER BY outcome_at, stage, issue_id""")
    ]


def test_finished_work_that_goes_back_to_work_is_a_returned_close(tracker: Warehouse) -> None:
    issue(tracker, (0, PROGRESS, DEV), (60, DONE, DEV), (120, PROGRESS, TESTER), (180, DONE, DEV))

    assert outcomes(tracker) == [("close", 60, DEV, True), ("close", 180, DEV, False)]


def test_a_return_after_fourteen_days_leaves_the_close_in_place(tracker: Warehouse) -> None:
    issue(tracker, (0, PROGRESS, DEV), (60, DONE, DEV), (60 + FIFTEEN_DAYS, PROGRESS, TESTER))

    assert outcomes(tracker) == [("close", 60, DEV, False)]


def test_a_status_kept_for_under_five_minutes_is_not_a_step(tracker: Warehouse) -> None:
    issue(
        tracker,
        (0, PROGRESS, DEV),
        (60, DONE, DEV),
        (62, PROGRESS, DEV),
        (120, DONE, DEV),
        (300, PROGRESS, DEV),
        (303, DONE, DEV),
    )

    assert outcomes(tracker) == [("close", 120, DEV, False)]


def test_an_issue_closed_as_cancelled_is_not_a_close(tracker: Warehouse) -> None:
    name_status_kinds(tracker)
    issue(tracker, (0, PROGRESS, DEV), (60, REJECTED, DEV), (120, PROGRESS, TESTER), (180, DONE, DEV))

    assert outcomes(tracker) == [("close", 180, DEV, False)]


def test_a_close_sent_on_to_verification_waits_for_its_result(tracker: Warehouse) -> None:
    name_status_kinds(tracker)
    issue(tracker, (0, PROGRESS, DEV), (60, DONE, DEV), (120, VERIFY, DEV), (180, DONE, TESTER))

    assert outcomes(tracker) == [("close", 180, DEV, False), ("verification", 180, DEV, False)]


def test_a_close_that_verification_opens_after_fourteen_days_stands(tracker: Warehouse) -> None:
    name_status_kinds(tracker)
    issue(
        tracker, (0, PROGRESS, DEV), (60, DONE, DEV), (60 + FIFTEEN_DAYS, VERIFY, DEV), (120 + FIFTEEN_DAYS, DONE, DEV)
    )

    assert outcomes(tracker) == [
        ("close", 60, DEV, False),
        ("close", 120 + FIFTEEN_DAYS, DEV, False),
        ("verification", 120 + FIFTEEN_DAYS, DEV, False),
    ]


def test_work_that_verification_sends_back_is_a_returned_verification(tracker: Warehouse) -> None:
    name_status_kinds(tracker)
    issue(
        tracker, (0, PROGRESS, DEV), (60, VERIFY, DEV), (120, PROGRESS, TESTER), (180, VERIFY, DEV), (240, DONE, TESTER)
    )

    assert outcomes(tracker) == [
        ("verification", 120, DEV, True),
        ("close", 240, DEV, False),
        ("verification", 240, DEV, False),
    ]


def test_an_account_excluded_on_the_same_source_returns_no_work(tracker: Warehouse) -> None:
    name_status_kinds(tracker)
    exclude_account(tracker, ROBOT)
    exclude_account(tracker, TESTER, source="source-other")
    issue(tracker, (0, PROGRESS, DEV), (60, DONE, DEV), (120, PROGRESS, ROBOT))
    issue(tracker, (0, PROGRESS, DEV), (70, VERIFY, DEV), (130, PROGRESS, ROBOT), issue_id="issue-2")
    issue(tracker, (0, PROGRESS, DEV), (80, DONE, DEV), (140, PROGRESS, TESTER), issue_id="issue-3")

    assert outcomes(tracker) == [("close", 60, DEV, False), ("close", 80, DEV, True)]


def test_a_bulk_move_returns_no_work(tracker: Warehouse) -> None:
    """Five issues that one account moves out of one status of one project within a minute are a bulk move."""
    bulk = [("issue", DONE, TESTER, quarter / 4) for quarter in range(5)]
    groups = {
        1000: (bulk, False),
        2000: ([(project, state, "", at) for project, state, _, at in bulk], False),
        3000: (bulk[:4], True),
        4000: ([(project, state, author, 2 * number) for number, (project, state, author, _) in enumerate(bulk)], True),
        5000: ([*bulk[:4], ("issue", DONE, DEV, 1)], True),
        6000: ([*bulk[:4], ("issue", REJECTED, TESTER, 1)], True),
        7000: ([*bulk[:4], ("OTHER", DONE, TESTER, 1)], True),
    }
    for closed, (moves, _) in groups.items():
        for number, (project, state, author, at) in enumerate(moves):
            issue(
                tracker,
                (0, PROGRESS, DEV),
                (closed, state, DEV),
                (closed + 60 + at, PROGRESS, author),
                issue_id=f"{project}-{closed + number}",
            )

    assert outcomes(tracker) == [
        ("close", closed, DEV, returned) for closed, (moves, returned) in groups.items() for _ in moves
    ]


def test_a_close_belongs_to_the_assignee_at_the_close(tracker: Warehouse) -> None:
    activity(tracker, "issue-1", "reassign", "field-1", account(DEV), account(TESTER), 90, TESTER)
    issue(tracker, (0, PROGRESS, DEV), (60, DONE, DEV), (120, PROGRESS, TESTER), assignee=TESTER)

    assert outcomes(tracker) == [("close", 60, DEV, True)]


def test_an_assignee_set_together_with_the_close_holds_it(tracker: Warehouse) -> None:
    issue(tracker, (0, PROGRESS, DEV), (60, DONE, DEV))
    activity(tracker, "issue-1", "zz-assign", "field-1", None, account(DEV), 60, DEV)

    assert outcomes(tracker) == [("close", 60, DEV, False)]


def test_a_hand_over_in_the_same_instant_leaves_the_close_with_its_worker(tracker: Warehouse) -> None:
    for number, (before, after) in enumerate(((DEV, TESTER), (DEV, None), (TESTER, DEV))):
        activity(
            tracker,
            f"issue-{number}",
            f"zz-assign-{number}",
            "field-1",
            account(before),
            account(after) if after else None,
            60 + number,
            DEV,
        )
        issue(tracker, (0, PROGRESS, DEV), (60 + number, DONE, DEV), issue_id=f"issue-{number}", assignee=after)

    assert outcomes(tracker) == [("close", 60, DEV, False), ("close", 61, DEV, False), ("close", 62, DEV, False)]


def test_an_unassigned_close_names_no_account(tracker: Warehouse) -> None:
    activity(tracker, "issue-1", "assign-later", "field-1", None, account(DEV), 90, DEV)
    issue(tracker, (0, PROGRESS, DEV), (60, DONE, DEV))

    assert outcomes(tracker) == [("close", 60, "", False)]


def test_with_no_status_kinds_only_the_category_decides(tracker: Warehouse) -> None:
    issue(tracker, (0, PROGRESS, DEV), (60, REJECTED, DEV), (120, VERIFY, DEV), (180, DONE, TESTER))

    assert outcomes(tracker) == [("close", 60, DEV, True), ("close", 180, DEV, False)]


def test_the_latest_valid_decision_names_the_kind_of_a_status(tracker: Warehouse) -> None:
    name_status_kind(tracker, DONE, "cancelled")
    name_status_kind(tracker, REJECTED, "cancelled", second=1)
    name_status_kind(tracker, REJECTED, "cancelled", second=2, is_deleted=1)
    name_status_kind(tracker, VERIFY, "verify")
    name_default_status_kind(tracker, "cancelled", second=1)
    name_default_status_kind(tracker, "verification", second=2)
    issue(tracker, (0, PROGRESS, DEV), (60, VERIFY, DEV), (120, REJECTED, DEV), (180, DONE, DEV))
    build(tracker)

    kinds = tracker.rows("SELECT status_id, status_kind FROM insight.task_status_entries ORDER BY event_order")

    assert [(row["status_id"], row["status_kind"]) for row in kinds] == [
        (OPEN["id"], "verification"),
        (PROGRESS["id"], "verification"),
        (VERIFY["id"], "verification"),
        (REJECTED["id"], "verification"),
        (DONE["id"], "cancelled"),
    ]
