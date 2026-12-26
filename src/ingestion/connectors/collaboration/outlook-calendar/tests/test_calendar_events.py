"""`calendar_events`: rounds of `calendarView/delta` per mailbox, gated by the app's calendar role."""

from __future__ import annotations

import logging
from typing import Any

import pytest
import requests_mock as rm
from airbyte_cdk.models import FailureType, Status
from conftest import (
    ALICE,
    BOB,
    CONFIG,
    NO_CALENDAR_ROLES,
    RANGE,
    ROUND_ID,
    TOKEN_URL,
    delta_link,
    delta_url,
    event,
    final_rounds,
    mock_token,
    mock_users,
    page,
    records,
    removed,
    run,
    saved_state,
)
from source_outlook_calendar import calendar
from source_outlook_calendar.source import SourceOutlookCalendar

NEVER_KEPT = ("subject", "location", "organizer", "onlineMeetingUrl", "attendees", "responseStatus", "start", "end")


def _round(user: dict[str, Any], *, range_end: str = "2026-07-20", token: str = "saved") -> dict[str, Any]:
    return {
        "round_id": "20260620T020000Z",
        "range_start": "2026-06-13",
        "range_end": range_end,
        "delta_link": delta_link(user, token),
    }


def _graph_paths(graph: rm.Mocker) -> list[str]:
    return [request.path for request in graph.request_history if request.method == "GET"]


@pytest.mark.parametrize(
    "app_name",
    ["Synthetic App", "Calendars.Read", '","roles":["Calendars.Read"],"x":"'],
    ids=["plain", "role-like-name", "roles-claim-in-name"],
)
def test_without_a_calendar_role_nothing_is_read_and_the_log_says_why(graph: rm.Mocker, app_name: str) -> None:
    mock_token(graph, roles=NO_CALENDAR_ROLES, app_name=app_name)

    output = run()

    assert records(output) == [], "no calendar role means no calendar rows"
    assert not output.errors, "a missing calendar permission must not fail the sync"
    assert _graph_paths(graph) == [], "no user list and no calendar request without the role"
    assert any("Calendars.ReadBasic.All" in log.log.message for log in output.logs), "the log must name the role"


def test_first_sync_reads_the_whole_round_and_keeps_no_personal_details(graph: rm.Mocker) -> None:
    mock_token(graph)
    mock_users(graph, ALICE)
    series = event("AAMkAGI-series", type="seriesMaster")
    graph.get(delta_url(ALICE), json=page([event(), series, removed("AAMkAGI-gone")], final_link=delta_link(ALICE)))

    output = run()

    rows = {row["kind"]: row for row in records(output)}
    assert sorted(rows) == ["event", "read", "removed"], "a series master never becomes a row"
    kept = rows["event"]
    assert kept["unique_key"] == f"test-tenant-m365-test-{ALICE['id']}-{ROUND_ID}-AAMkAGI-event-1"
    assert (kept["start_time"], kept["end_time"]) == ("2026-06-29T09:00:00.0000000", "2026-06-29T09:30:00.0000000")
    assert (kept["response"], kept["showAs"], kept["round_id"]) == ("accepted", "busy", ROUND_ID)
    assert (kept["range_start"], kept["range_end"]) == ("2026-06-24", "2026-07-31")
    assert kept["other_invitees"] == 2, "the owner (any case, by UPN or mail) and the room are not other people"
    assert not set(NEVER_KEPT) & set(kept), "subjects, places, people and raw times must never be stored"
    assert rows["removed"]["id"] == "AAMkAGI-gone"
    assert rows["read"]["read_on"] == "2026-07-01"
    assert final_rounds(output)[ALICE["id"]]["delta_link"] == delta_link(ALICE)


def test_next_sync_asks_only_for_the_changes_of_the_saved_round(graph: rm.Mocker) -> None:
    mock_token(graph)
    mock_users(graph, ALICE)
    graph.get(
        delta_link(ALICE, "saved"), json=page([removed("AAMkAGI-event-1")], final_link=delta_link(ALICE, "after"))
    )

    output = run(state=saved_state({ALICE["id"]: _round(ALICE)}))

    rows = records(output)
    assert [row["kind"] for row in rows] == ["removed", "read"]
    assert rows[0]["unique_key"] == f"test-tenant-m365-test-{ALICE['id']}-20260620T020000Z-AAMkAGI-event-1", (
        "a removal must replace the event row of the same round"
    )
    assert _graph_paths(graph)[-1].endswith("/calendarview/delta")
    assert graph.request_history[-1].qs.get("$deltatoken") == ["saved"], "the saved round continues, no full read"
    assert final_rounds(output)[ALICE["id"]]["delta_link"] == delta_link(ALICE, "after")


@pytest.mark.parametrize(
    ("saved", "answer"),
    [
        pytest.param({"range_end": "2026-07-01"}, None, id="range-ran-out"),
        pytest.param({}, 410, id="token-refused-410"),
        pytest.param({}, 400, id="token-refused-400"),
    ],
)
def test_a_new_round_starts_with_a_full_read(graph: rm.Mocker, saved: dict[str, str], answer: int | None) -> None:
    mock_token(graph)
    mock_users(graph, ALICE)
    if answer:
        graph.get(
            delta_link(ALICE, "saved"),
            status_code=answer,
            json={"error": {"code": "syncStateNotFound", "message": "x"}},
        )
    graph.get(delta_url(ALICE), json=page([event()], final_link=delta_link(ALICE)))

    output = run(state=saved_state({ALICE["id"]: _round(ALICE, **saved)}))

    assert {row["round_id"] for row in records(output)} == {ROUND_ID}, "every row belongs to the new round"
    assert final_rounds(output)[ALICE["id"]]["round_id"] == ROUND_ID
    assert not output.errors


def test_calendar_days_from_the_secret_sets_how_far_back_a_round_starts(graph: rm.Mocker) -> None:
    mock_token(graph)
    mock_users(graph, ALICE)
    graph.get(
        delta_url(ALICE, {**RANGE, "startDateTime": "2026-06-17T00:00:00Z"}),
        json=page([], final_link=delta_link(ALICE)),
    )

    output = run(config={**CONFIG, "calendar_days": "14"})

    assert [row["kind"] for row in records(output)] == ["read"], "an empty round is still recorded as read"
    assert records(output)[0]["range_start"] == "2026-06-17"


@pytest.mark.parametrize(
    ("status", "code", "message"),
    [
        pytest.param(404, "MailboxNotEnabledForRESTAPI", "The mailbox is either inactive.", id="no-mailbox"),
        pytest.param(
            403, "ErrorAccessDenied", "Blocked by tenant configured AppOnly AccessPolicy settings.", id="policy"
        ),
        pytest.param(403, "ErrorAccessDenied", "Access to OData is disabled.", id="policy-documented-message"),
    ],
)
def test_mailboxes_graph_cannot_open_are_skipped(graph: rm.Mocker, status: int, code: str, message: str) -> None:
    mock_token(graph)
    mock_users(graph, ALICE, BOB)
    graph.get(delta_url(ALICE), status_code=status, json={"error": {"code": code, "message": message}})
    graph.get(delta_url(BOB), json=page([event("AAMkAGI-bob")], final_link=delta_link(BOB)))

    output = run(state=saved_state({ALICE["id"]: _round(ALICE, range_end="2026-07-01")}))

    assert {row["user_id"] for row in records(output)} == {BOB["id"]}
    assert not output.errors, "a skipped mailbox must not fail the sync"
    assert set(final_rounds(output)) == {BOB["id"]}, "a skipped mailbox keeps no round"


def test_a_denied_calendar_despite_the_role_fails_as_a_config_error(graph: rm.Mocker) -> None:
    mock_token(graph)
    mock_users(graph, ALICE)
    graph.get(
        delta_url(ALICE), status_code=403, json={"error": {"code": "ErrorAccessDenied", "message": "Access is denied."}}
    )

    output = run(expecting_exception=True)

    assert output.errors, "the sync must fail"
    assert output.errors[0].trace.error.failure_type == FailureType.config_error


def test_mailboxes_no_longer_listed_drop_their_rounds(graph: rm.Mocker) -> None:
    mock_token(graph)
    mock_users(graph, ALICE)
    graph.get(delta_link(ALICE, "saved"), json=page([], final_link=delta_link(ALICE, "after")))

    output = run(state=saved_state({ALICE["id"]: _round(ALICE), BOB["id"]: _round(BOB)}))

    assert set(final_rounds(output)) == {ALICE["id"]}


def test_state_is_sent_once_per_batch_of_mailboxes(graph: rm.Mocker, monkeypatch: pytest.MonkeyPatch) -> None:
    carol = {
        **BOB,
        "id": "00000000-0000-0000-0000-0000000000c3",
        "userPrincipalName": "carol@example.com",
        "mail": "carol@example.com",
    }
    monkeypatch.setattr(calendar, "MAILBOXES_PER_SLICE", 2)
    mock_token(graph)
    mock_users(graph, ALICE, BOB, carol)
    for user in (ALICE, BOB, carol):
        graph.get(delta_url(user), json=page([], final_link=delta_link(user)))

    output = run()

    assert len(output.state_messages) == 2, "one state per slice of two mailboxes, not one per mailbox"
    assert set(final_rounds(output)) == {ALICE["id"], BOB["id"], carol["id"]}


def test_users_without_a_mail_address_are_not_read(graph: rm.Mocker) -> None:
    mock_token(graph)
    mock_users(graph, {**BOB, "mail": None}, ALICE)
    graph.get(delta_url(ALICE), json=page([], final_link=delta_link(ALICE)))

    run()

    assert not [path for path in _graph_paths(graph) if BOB["id"] in path]


def test_a_throttled_request_waits_as_graph_asks(graph: rm.Mocker, waits: list[float]) -> None:
    mock_token(graph)
    mock_users(graph, ALICE)
    graph.get(
        delta_url(ALICE),
        [
            {"status_code": 429, "headers": {"Retry-After": "3"}, "json": {"error": {"code": "TooManyRequests"}}},
            {"json": page([event()], final_link=delta_link(ALICE))},
        ],
    )

    output = run()

    assert waits == [3.0]
    assert [row["kind"] for row in records(output)] == ["event", "read"]


def test_a_round_whose_pages_follow_next_links_is_read_to_the_end(graph: rm.Mocker) -> None:
    mock_token(graph)
    mock_users(graph, ALICE)
    second = f"{delta_url(ALICE)}&$skiptoken=page2"
    graph.get(delta_url(ALICE), json=page([event()], next_link=second))
    graph.get(second, json=page([event("AAMkAGI-event-2")], final_link=delta_link(ALICE)))

    output = run()

    assert [row["id"] for row in records(output) if row["kind"] == "event"] == ["AAMkAGI-event-1", "AAMkAGI-event-2"]


@pytest.mark.parametrize(
    ("roles", "expected"),
    [
        pytest.param(("Calendars.ReadBasic.All",), "Calendars are read.", id="granted"),
        pytest.param(NO_CALENDAR_ROLES, "Calendars are not read", id="no-role"),
    ],
)
def test_connection_check_passes_and_says_whether_calendars_are_read(
    graph: rm.Mocker, roles: tuple[str, ...], expected: str
) -> None:
    mock_token(graph, roles=roles)

    result = SourceOutlookCalendar().check(logging.getLogger("test"), CONFIG)

    assert result.status == Status.SUCCEEDED
    assert result.message.startswith(expected)


def test_connection_check_fails_on_a_rejected_client_secret(graph: rm.Mocker) -> None:
    graph.post(TOKEN_URL, status_code=401, json={"error": "invalid_client"})

    result = SourceOutlookCalendar().check(logging.getLogger("test"), CONFIG)

    assert result.status == Status.FAILED


def test_a_malformed_user_fails_the_sync_without_echoing_its_values(graph: rm.Mocker) -> None:
    mock_token(graph)
    mock_users(graph, {"mail": "hidden.person@example.com"})

    output = run(expecting_exception=True)

    assert output.errors, "a user entry without an id must fail the sync"
    logged = " ".join(log.log.message for log in output.logs) + " ".join(str(e) for e in output.errors)
    assert "hidden.person@example.com" not in logged, "a failure must name fields, never their values"
