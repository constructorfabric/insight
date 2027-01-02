import json
from uuid import UUID

import pytest
from conftest import SOURCE, TENANT, Warehouse
from test_status_entries import bind_roles, state_field, status_values, user

MINUTE_MS = 60_000
START_MS = 1767312000000
FOURTEEN_DAYS = 14 * 24 * 60
FIFTEEN_DAYS = 15 * 24 * 60
OBSERVED = "2026-03-01T00:00:00"

OPEN = {"id": "state-open", "name": "Alpha", "isResolved": False, "$type": "StateBundleElement"}
PROGRESS = {"id": "state-progress", "name": "Beta", "isResolved": False, "$type": "StateBundleElement"}
VERIFY = {"id": "state-verify", "name": "Gamma", "isResolved": False, "$type": "StateBundleElement"}
REVIEW = {"id": "state-review", "name": "Theta", "isResolved": False, "$type": "StateBundleElement"}
DONE = {"id": "state-done", "name": "Delta", "isResolved": True, "$type": "StateBundleElement"}
DUPLICATE = {"id": "resolution-duplicate", "name": "Zeta", "$type": "EnumBundleElement"}
FIXED = {"id": "resolution-fixed", "name": "Eta", "$type": "EnumBundleElement"}
REJECTED = {"id": "state-rejected", "name": "Epsilon", "isResolved": True, "$type": "StateBundleElement"}

DEV = "user-dev"
TESTER = "user-tester"
ROBOT = "User-Robot"
OTHER_TENANT = "cccccccc-3333-4333-8333-333333333333"
EXCLUDED_PERSON = "ffffffff-ffff-ffff-ffff-ffffffffffff"

State = dict[str, str | bool]
Step = tuple[float, State, str]


@pytest.fixture
def tracker(case: Warehouse) -> Warehouse:
    case.client.command("TRUNCATE TABLE IF EXISTS identity.identity_persons")
    bind_roles(case, "field-state")
    status_values(case, "field-state", values=(OPEN, PROGRESS, VERIFY, REVIEW))
    status_values(case, "field-state", values=(DONE, REJECTED), is_resolved=True)
    # INVARIANT: the staging models derive the first value of a field only for
    # an issue created after the activity feed starts.
    activity(case, "issue-earlier", "feed-start", "field-1", None, account(DEV), -24 * 60, DEV)
    return case


def decide(
    case: Warehouse,
    field: str,
    value: State,
    target: str,
    *,
    second: int = 0,
    is_deleted: int = 0,
    tenant: str = TENANT,
    source: str = SOURCE,
) -> None:
    case.client.command(f"""INSERT INTO config.field_value_map
        (insight_tenant_id, insight_source_id, data_source, field, source_key, valid_from, recorded_at,
         target_value, display_name, is_deleted)
        VALUES ('{tenant}', '{source}', 'youtrack', '{field}', '{value["id"]}', toDateTime64(0, 3),
                toDateTime64({second}, 3), '{target}', '{value["name"]}', {is_deleted})""")


def name_default_status_kind(case: Warehouse, kind: str, *, second: int = 0) -> None:
    case.client.command(f"""INSERT INTO config.field_value_defaults
        (insight_tenant_id, insight_source_id, field, valid_from, recorded_at, default_value)
        VALUES ('{TENANT}', '{SOURCE}', 'status_kind', toDateTime64(0, 3), toDateTime64({second}, 3),
                '{kind}')""")


def name_status_kinds(case: Warehouse) -> None:
    decide(case, "status_kind", REJECTED, "cancelled")
    decide(case, "status_kind", VERIFY, "verification")


def exclude_account(case: Warehouse, account_id: str, *, source: str = SOURCE) -> None:
    case.client.command(f"""INSERT INTO identity.identity_persons
        (id, value_type, insight_source_type, insight_source_id, insight_tenant_id, value_id, value_effective,
         person_id, author_person_id, created_at, _synced_at)
        SELECT 1, 'id', 'youtrack', toUUID(UUIDNumToString(sipHash128('{source}'))), toUUID('{TENANT}'),
               '{account_id.lower()}', '{account_id.lower()}', toUUID('{EXCLUDED_PERSON}'), toUUID('{UUID(int=0)}'),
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


def issue(
    case: Warehouse,
    *steps: Step,
    issue_id: str = "issue-1",
    assignee: str | None = DEV,
    created: int = -24 * 60,
    now_in: State | None = None,
    resolved: int | None = None,
    observed: str = OBSERVED,
    extra_fields: tuple[dict[str, object], ...] = (),
) -> None:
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
            "created": START_MS + created * MINUTE_MS,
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
                    state_field("field-state", now_in or before),
                    *extra_fields,
                ]
            ),
            "issue_json": json.dumps(
                {
                    "summary": "Synthetic issue",
                    "description": "",
                    "links": [],
                    "resolved": None if resolved is None else START_MS + resolved * MINUTE_MS,
                }
            ),
        },
        observed,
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


def statuses_with_no_kind(case: Warehouse) -> list[str]:
    case.dbt("test", "--select", "assert_open_statuses_have_a_kind")
    return [
        row["status_id"]
        for row in case.rows(
            "SELECT status_id FROM dbt_test__audit.assert_open_statuses_have_a_kind ORDER BY status_id"
        )
    ]


def test_finished_work_that_goes_back_to_work_is_a_returned_close(tracker: Warehouse) -> None:
    issue(tracker, (0, PROGRESS, DEV), (60, DONE, DEV), (120, PROGRESS, TESTER), (180, DONE, DEV))

    assert outcomes(tracker) == [("close", 60, DEV, True), ("close", 180, DEV, False)]


def test_only_a_close_stands_after_fourteen_days(tracker: Warehouse) -> None:
    name_status_kinds(tracker)
    issue(tracker, (0, PROGRESS, DEV), (60, DONE, DEV), (60 + FIFTEEN_DAYS, PROGRESS, TESTER))
    issue(tracker, (0, PROGRESS, DEV), (60, VERIFY, DEV), (60 + FIFTEEN_DAYS, PROGRESS, TESTER), issue_id="issue-2")
    issue(tracker, (0, PROGRESS, DEV), (70, DONE, DEV), (70 + FOURTEEN_DAYS, PROGRESS, TESTER), issue_id="issue-3")

    assert outcomes(tracker) == [
        ("close", 60, DEV, False),
        ("close", 70, DEV, True),
        ("verification", 60 + FIFTEEN_DAYS, DEV, True),
    ]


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
    issue(tracker, (0, PROGRESS, DEV), (400, DONE, DEV), (405, PROGRESS, DEV), issue_id="issue-2")

    assert outcomes(tracker) == [("close", 120, DEV, False), ("close", 400, DEV, True)]


def test_an_issue_closed_as_cancelled_is_not_a_close(tracker: Warehouse) -> None:
    name_status_kinds(tracker)
    issue(tracker, (0, PROGRESS, DEV), (60, REJECTED, DEV), (120, PROGRESS, TESTER), (180, DONE, DEV))
    issue(tracker, (0, PROGRESS, DEV), (60, VERIFY, DEV), (120, REJECTED, TESTER), issue_id="issue-2")

    assert outcomes(tracker) == [("close", 180, DEV, False)]


def test_a_close_with_a_duplicate_resolution_is_not_a_close(tracker: Warehouse) -> None:
    tracker.client.command(f"""INSERT INTO config.task_field_roles
        (insight_tenant_id, insight_source_id, data_source, field_id, valid_from, recorded_at, role)
        VALUES ('{TENANT}', '{SOURCE}', 'youtrack', 'field-resolution', toDateTime64(0, 3), now64(3), 'resolution')""")
    decide(tracker, "resolution", DUPLICATE, "duplicate")
    decide(tracker, "resolution", FIXED, "fixed")
    for number, (before, after, minute) in enumerate(
        ((None, DUPLICATE, 61), (DUPLICATE, None, 120), (None, FIXED, 180))
    ):
        activity(tracker, "issue-1", f"zz-resolution-{number}", "field-resolution", before, after, minute, DEV)
    issue(
        tracker,
        (0, PROGRESS, DEV),
        (60, DONE, DEV),
        (120, PROGRESS, TESTER),
        (180, DONE, DEV),
        extra_fields=(
            {
                "id": "issue-resolution",
                "name": "Synthetic resolution",
                "$type": "SingleEnumIssueCustomField",
                "projectCustomField": {"field": {"id": "field-resolution"}},
                "value": FIXED,
            },
        ),
    )

    assert outcomes(tracker) == [("close", 180, DEV, False)]


def test_a_move_between_two_statuses_of_one_phase_stays_with_the_first(tracker: Warehouse) -> None:
    decide(tracker, "status_kind", VERIFY, "verification")
    decide(tracker, "status_kind", REVIEW, "verification")
    for number, reassigned in enumerate((61, 90)):
        activity(
            tracker,
            f"issue-{number}",
            f"reassign-{number}",
            "field-1",
            account(DEV),
            account(TESTER),
            reassigned,
            TESTER,
        )
        issue(
            tracker,
            (0, PROGRESS, DEV),
            (60 + number, DONE, DEV),
            (reassigned + 1, REJECTED, TESTER),
            issue_id=f"issue-{number}",
            assignee=TESTER,
        )
    activity(tracker, "issue-2", "reassign-2", "field-1", account(DEV), account(TESTER), 61, TESTER)
    issue(
        tracker,
        (0, PROGRESS, DEV),
        (60, VERIFY, DEV),
        (62, REVIEW, TESTER),
        (120, PROGRESS, TESTER),
        issue_id="issue-2",
        assignee=TESTER,
    )

    assert outcomes(tracker) == [("close", 60, DEV, False), ("close", 61, DEV, False), ("verification", 120, DEV, True)]


def test_a_close_sent_on_to_verification_waits_for_its_result(tracker: Warehouse) -> None:
    name_status_kinds(tracker)
    issue(tracker, (0, PROGRESS, DEV), (60, DONE, DEV), (120, VERIFY, DEV), (180, DONE, TESTER))

    assert outcomes(tracker) == [("close", 180, DEV, False), ("verification", 180, DEV, False)]


def test_a_close_that_verification_opens_after_fourteen_days_stands(tracker: Warehouse) -> None:
    name_status_kinds(tracker)
    issue(
        tracker, (0, PROGRESS, DEV), (60, DONE, DEV), (60 + FIFTEEN_DAYS, VERIFY, DEV), (120 + FIFTEEN_DAYS, DONE, DEV)
    )
    issue(
        tracker,
        (0, PROGRESS, DEV),
        (70, DONE, DEV),
        (70 + FOURTEEN_DAYS, VERIFY, DEV),
        (130 + FOURTEEN_DAYS, DONE, DEV),
        issue_id="issue-2",
    )

    assert outcomes(tracker) == [
        ("close", 60, DEV, False),
        ("close", 130 + FOURTEEN_DAYS, DEV, False),
        ("verification", 130 + FOURTEEN_DAYS, DEV, False),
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


def test_a_return_belongs_to_the_person_who_ended_the_stay(tracker: Warehouse) -> None:
    name_status_kinds(tracker)
    exclude_account(tracker, ROBOT)
    issue(tracker, (0, PROGRESS, DEV), (60, DONE, DEV), (120, OPEN, TESTER), (121, PROGRESS, ROBOT))
    issue(tracker, (0, PROGRESS, DEV), (70, DONE, DEV), (120, OPEN, ROBOT), (121, PROGRESS, TESTER), issue_id="issue-2")
    issue(tracker, (0, PROGRESS, DEV), (80, DONE, DEV), (120, VERIFY, ROBOT), (123, PROGRESS, DEV), issue_id="issue-3")
    issue(tracker, (0, PROGRESS, DEV), (90, DONE, DEV), (120, VERIFY, DEV), (123, PROGRESS, ROBOT), issue_id="issue-4")

    assert outcomes(tracker) == [
        ("close", 60, DEV, True),
        ("close", 70, DEV, False),
        ("close", 80, DEV, True),
        ("close", 90, DEV, False),
    ]


def test_a_return_that_no_event_recorded_counts(tracker: Warehouse) -> None:
    for number in range(5):
        issue(tracker, (0, PROGRESS, DEV), (60, DONE, DEV), now_in=PROGRESS, issue_id=f"issue-{number}")
        issue(tracker, (0, PROGRESS, DEV), (80, DONE, DEV), (120, PROGRESS, ""), issue_id=f"issue-1{number}")
    issue(tracker, (0, PROGRESS, DEV), (120, DONE, DEV), now_in=PROGRESS, issue_id="issue-20")

    assert outcomes(tracker) == [
        *[("close", 60, DEV, True)] * 5,
        *[("close", 80, DEV, False)] * 5,
        ("close", 120, DEV, True),
    ]


def test_a_return_that_no_event_recorded_counts_after_a_sync_that_saw_the_close(tracker: Warehouse) -> None:
    issue(tracker, (0, PROGRESS, DEV), (60, DONE, DEV), observed="2026-01-02T01:03:00")
    build(tracker)
    issue(tracker, now_in=PROGRESS)

    assert outcomes(tracker) == [("close", 60, DEV, True)]


def test_a_verification_that_ends_with_no_event_recorded_counts(tracker: Warehouse) -> None:
    name_status_kinds(tracker)
    issue(
        tracker,
        (0, PROGRESS, DEV),
        (10, DONE, DEV),
        (20, PROGRESS, TESTER),
        (60, VERIFY, DEV),
        now_in=DONE,
        resolved=62,
    )

    assert outcomes(tracker) == [("close", 10, DEV, True), ("close", 62, DEV, False), ("verification", 62, DEV, False)]


def test_new_issues_do_not_make_a_return_a_bulk_move(tracker: Warehouse) -> None:
    issue(tracker, (0, PROGRESS, DEV), (60, DONE, DEV), (120, OPEN, ""))
    for number in range(2, 6):
        issue(tracker, (200, PROGRESS, DEV), issue_id=f"issue-{number}", created=120)
    for number, second in enumerate((0, 20, 40, 100, 110)):
        issue(tracker, (0, PROGRESS, DEV), (80, DONE, DEV), (300 + second / 60, OPEN, ""), issue_id=f"issue-1{number}")
    issue(tracker, (400, PROGRESS, DEV), issue_id="issue-20", created=301)

    assert outcomes(tracker) == [("close", 60, DEV, True)] + [("close", 80, DEV, True)] * 5


def test_a_bulk_move_returns_no_work(tracker: Warehouse) -> None:
    bulk = [("issue", PROGRESS, TESTER, 25 * number) for number in range(5)]
    groups = {
        1000: (bulk, False),
        2000: ([(project, state, "", second) for project, state, _, second in bulk], False),
        3000: (bulk[:4], True),
        4000: ([("issue", PROGRESS, TESTER, 40 * number) for number in range(5)], True),
        5000: ([*bulk[:4], ("issue", PROGRESS, DEV, 100)], True),
        6000: ([*bulk[:4], ("issue", OPEN, TESTER, 100)], True),
        7000: ([*bulk[:4], ("OTHER", PROGRESS, TESTER, 100)], True),
        8000: ([*[("issue", PROGRESS, TESTER, 0)] * 4, ("issue", PROGRESS, TESTER, 60.9)], True),
        9000: ([*[("issue", PROGRESS, TESTER, 0)] * 4, ("issue", PROGRESS, TESTER, 60)], False),
    }
    for closed, (moves, _) in groups.items():
        for number, (project, state, author, second) in enumerate(moves):
            issue(
                tracker,
                (0, PROGRESS, DEV),
                (closed, DONE, DEV),
                (closed + 60 + second / 60, state, author),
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
    user(tracker, DEV, "dev@example.com", "Dev")
    user(tracker, TESTER, "tester@example.com", "Tester")
    hand_overs = ((DEV, TESTER, DEV), (DEV, None, DEV), (DEV, None, ""), (TESTER, DEV, DEV))
    for number, (before, after, author) in enumerate(hand_overs):
        activity(
            tracker,
            f"issue-{number}",
            f"zz-assign-{number}",
            "field-1",
            account(before),
            account(after) if after else None,
            60 + number,
            author,
        )
        issue(tracker, (0, PROGRESS, DEV), (60 + number, DONE, author), issue_id=f"issue-{number}", assignee=after)

    assert outcomes(tracker) == [("close", 60 + number, DEV, False) for number in range(len(hand_overs))]
    entries = tracker.rows(f"""SELECT account_id, worker_account_id, worker_entity_id
        FROM insight.task_status_entries
        WHERE status_id = '{DONE["id"]}' ORDER BY issue_id""")
    assert [(row["account_id"], row["worker_account_id"], row["worker_entity_id"]) for row in entries] == [
        (after or "", DEV, "dev@example.com") for _, after, _ in hand_overs
    ]


def test_an_unassigned_close_names_no_account(tracker: Warehouse) -> None:
    activity(tracker, "issue-1", "assign-later", "field-1", None, account(DEV), 90, DEV)
    issue(tracker, (0, PROGRESS, DEV), (60, DONE, DEV))

    assert outcomes(tracker) == [("close", 60, "", False)]


def test_with_no_status_kinds_only_the_category_decides(tracker: Warehouse) -> None:
    issue(tracker, (0, PROGRESS, DEV), (60, REJECTED, DEV), (120, VERIFY, DEV), (180, DONE, TESTER))

    assert outcomes(tracker) == [("close", 60, DEV, True), ("close", 180, DEV, False)]


def test_the_latest_valid_decision_names_the_kind_of_a_status(tracker: Warehouse) -> None:
    decide(tracker, "status_kind", DONE, "cancelled")
    decide(tracker, "status_kind", REJECTED, "cancelled", second=1)
    decide(tracker, "status_kind", REJECTED, "cancelled", second=2, is_deleted=1)
    decide(tracker, "status_kind", VERIFY, "verify")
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


def test_an_open_status_with_no_kind_is_reported_per_tenant_and_source(tracker: Warehouse) -> None:
    issue(tracker, (0, PROGRESS, DEV), (60, VERIFY, DEV), (120, DONE, TESTER))
    name_default_status_kind(tracker, "unknown")
    decide(tracker, "status_kind", PROGRESS, "unknown", source="source-other")
    decide(tracker, "status_kind", PROGRESS, "unknown", tenant=OTHER_TENANT)
    build(tracker)

    assert statuses_with_no_kind(tracker) == []

    decide(tracker, "status_kind", VERIFY, "verification")
    decide(tracker, "status_kind", OPEN, "unknown")
    decide(tracker, "status_kind", PROGRESS, "unknown")
    decide(tracker, "status_kind", PROGRESS, "unknown", second=1, is_deleted=1)

    assert statuses_with_no_kind(tracker) == [PROGRESS["id"]]
