"""A day's member activity arrives whole, or carries what shows it came back short.

`claude_team_member_activity` asks for one day sorted by `days_active`, and on a
one-day read every member ties on that sort, so a page walk is not exact. The
connector walks every page the vendor says exists, by `has_more` rather than by
page length. The envelope stream walks the same pages and stores each one's
paging fields, `total` and the number of members it returned; the staging gate
compares those with the distinct members the read stored. Every read keeps its
own rows, so a later read never replaces an earlier one.
"""

from __future__ import annotations

import json
import time

import pytest
from config import MEMBER_ACTIVITY_URL, ClaudeTeamConfigBuilder
from connector_tests import (
    HttpMocker,
    HttpRequest,
    HttpResponse,
    assert_records_conform,
    load_fixture,
    read_stream,
    read_streams,
)
from freezegun import freeze_time

_CONNECTOR = "ai/claude-team"
_MEMBER_STREAM = "claude_team_member_activity"
_ORG_STREAM = "claude_team_member_activity_org"
_DAY = "2026-08-19"
_NEXT_DAY = "2026-08-20"
_NOW = f"{_NEXT_DAY}T11:30:00Z"
_PAGE_SIZE = 100


def _member(index: int) -> dict:
    return load_fixture(
        __file__,
        "member_activity_user.json",
        account_uuid=f"00000000-0000-4000-8000-{index:012d}",
        email=f"user{index}@example.com",
    )


def _page(members: list[dict], *, page: int, total: int, has_more: bool, truncated: bool = False) -> HttpResponse:
    body = load_fixture(
        __file__,
        "member_activity_page.json",
        members=members,
        page=page,
        total=total,
        has_more=has_more,
        truncated=truncated,
        data_as_of=_DAY,
    )
    return HttpResponse(body=json.dumps(body), status_code=200)


def _params(page: int, day: str = _DAY) -> dict[str, str]:
    return {
        "sort": "days_active",
        "order": "desc",
        "page": str(page),
        "page_size": str(_PAGE_SIZE),
        "start_date": day,
        "end_date": day,
    }


def _refused(message: str) -> HttpResponse:
    body = {"type": "error", "error": {"type": "invalid_request_error", "message": message}}
    return HttpResponse(body=json.dumps(body), status_code=400)


def _config() -> dict:
    return ClaudeTeamConfigBuilder().with_start_date(_DAY).build()


def _uuids(output) -> list[str]:
    return [r.record.data["account_uuid"] for r in output.records]


def test_the_walk_follows_has_more_past_a_short_page(http_mocker: HttpMocker) -> None:
    """A page can come back shorter than the page size while more remain, so the
    walk stops on `has_more`, not on the first short page."""
    first = [_member(i) for i in range(1, 99)]
    second = [_member(i) for i in range(99, 106)]
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1)), _page(first, page=1, total=105, has_more=True)
    )
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(2)), _page(second, page=2, total=105, has_more=False)
    )

    with freeze_time(_NOW):
        output = read_stream(_CONNECTOR, _MEMBER_STREAM, _config())

    assert not output.errors, f"the read failed: {output.errors}"
    assert sorted(_uuids(output)) == sorted(m["account_uuid"] for m in first + second)


def test_each_read_of_a_day_keeps_its_own_member_rows(http_mocker: HttpMocker) -> None:
    """Keyed on day and account alone, the second read's row would replace the first's,
    and the gate could not fall back to the first read when the second one fails."""
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1)), _page([_member(1)], page=1, total=1, has_more=False)
    )
    later = f"{_NEXT_DAY}T23:50:00Z"

    keys = []
    for read_at in (_NOW, later):
        with freeze_time(read_at):
            row = read_stream(_CONNECTOR, _MEMBER_STREAM, _config()).records[0].record.data
        assert row["metric_date"] == _DAY
        keys.append(row["unique_key"])

    account = _member(1)["account_uuid"]
    assert keys == [
        f"test-tenant-test-source-{_DAY}-{account}-{_NOW}",
        f"test-tenant-test-source-{_DAY}-{account}-{later}",
    ]


def test_bronze_keeps_every_field_the_source_returns(http_mocker: HttpMocker) -> None:
    """Strict conformance fails on a response field the stream schema does not
    declare, which would never become a Bronze column."""
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1)), _page([_member(1)], page=1, total=1, has_more=False)
    )

    with freeze_time(_NOW):
        members = read_stream(_CONNECTOR, _MEMBER_STREAM, _config())
        envelopes = read_stream(_CONNECTOR, _ORG_STREAM, _config())

    assert members.records and envelopes.records
    assert_records_conform(members.records, _CONNECTOR, _MEMBER_STREAM)
    assert_records_conform(envelopes.records, _CONNECTOR, _ORG_STREAM)


def test_the_envelope_carries_the_day_s_total_per_read(http_mocker: HttpMocker) -> None:
    """The gate needs the read's own `total` and `truncated` and the members the page
    returned, the member rows stored once rather than again inside the envelope, and
    the page and the read in the key so neither another page nor a later read
    replaces this envelope."""
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1)),
        _page([_member(1), _member(2)], page=1, total=3, has_more=False, truncated=True),
    )

    with freeze_time(_NOW):
        output = read_stream(_CONNECTOR, _ORG_STREAM, _config())

    assert not output.errors, f"the read failed: {output.errors}"
    assert len(output.records) == 1
    envelope = output.records[0].record.data
    assert envelope["total"] == 3
    assert envelope["truncated"] is True
    assert envelope["members_returned"] == 2
    assert envelope["metric_date"] == _DAY
    assert "members" not in envelope
    assert envelope["unique_key"] == f"test-tenant-test-source-{_DAY}-1-{_NOW}"


def test_the_envelope_stream_stores_every_page_of_the_walk(http_mocker: HttpMocker) -> None:
    """The gate proves a walk complete from its pages: 1..n, the last one without
    `has_more`, one `total` throughout, and how many members each page returned."""
    first = [_member(i) for i in range(1, 99)]
    second = [_member(i) for i in range(99, 106)]
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1)), _page(first, page=1, total=105, has_more=True)
    )
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(2)), _page(second, page=2, total=105, has_more=False)
    )

    with freeze_time(_NOW):
        output = read_stream(_CONNECTOR, _ORG_STREAM, _config())

    assert not output.errors, f"the read failed: {output.errors}"
    pages = sorted(
        (r.record.data["page"], r.record.data["has_more"], r.record.data["total"], r.record.data["members_returned"])
        for r in output.records
    )
    assert pages == [(1, True, 105, 98), (2, False, 105, 7)]
    assert len({r.record.data["unique_key"] for r in output.records}) == 2


def test_a_page_that_counts_members_it_does_not_return_is_kept(http_mocker: HttpMocker) -> None:
    """`total` above zero with no members is the vendor counting accounts it does not
    return. Its envelope is stored, so the day is reported rather than silent."""
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1)), _page([], page=1, total=3, has_more=False)
    )

    with freeze_time(_NOW):
        output = read_streams(_CONNECTOR, [_MEMBER_STREAM, _ORG_STREAM], _config())

    assert not output.errors, f"the read failed: {output.errors}"
    stored = [(r.record.stream, r.record.data["total"], r.record.data["members_returned"]) for r in output.records]
    assert stored == [(_ORG_STREAM, 3, 0)]


def test_a_member_repeated_across_pages_shows_against_the_page_counts(http_mocker: HttpMocker) -> None:
    """An unstable sort can serve a member on two pages and skip another while every
    request succeeds. The pages then returned more members than the read holds
    distinct accounts, which is what the gate compares; `total` is not trusted."""
    first = [_member(1), _member(2)]
    second = [_member(2), _member(3)]
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1)), _page(first, page=1, total=4, has_more=True)
    )
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(2)), _page(second, page=2, total=4, has_more=False)
    )

    with freeze_time(_NOW):
        output = read_streams(_CONNECTOR, [_MEMBER_STREAM, _ORG_STREAM], _config())

    assert not output.errors, f"the read failed: {output.errors}"
    returned = sum(r.record.data["members_returned"] for r in output.records if r.record.stream == _ORG_STREAM)
    accounts = {r.record.data["account_uuid"] for r in output.records if r.record.stream == _MEMBER_STREAM}
    assert (returned, len(accounts)) == (4, 3)


def test_a_403_leaves_both_streams_empty_and_the_sync_green(http_mocker: HttpMocker) -> None:
    """A session that is not an organisation Owner or Primary Owner gets 403; the streams
    yield nothing instead of failing the sync."""
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1)),
        HttpResponse(body=json.dumps({"error": "forbidden"}), status_code=403),
    )

    with freeze_time(_NOW):
        members = read_stream(_CONNECTOR, _MEMBER_STREAM, _config())
        envelopes = read_stream(_CONNECTOR, _ORG_STREAM, _config())

    assert not members.errors and not envelopes.errors
    assert members.records == [] and envelopes.records == []


def test_a_start_date_before_the_vendor_floor_asks_for_no_earlier_day(http_mocker: HttpMocker) -> None:
    """The endpoint holds nothing before 2026-01-01, so a start_date set for the Claude
    Code streams' older floor begins the member activity walk at 2026-01-01."""
    day = "2026-01-01"
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1, day)),
        _page([_member(1)], page=1, total=1, has_more=False),
    )
    config = ClaudeTeamConfigBuilder().with_start_date("2025-12-30").build()

    with freeze_time("2026-01-02T23:50:00Z"):
        output = read_streams(_CONNECTOR, [_MEMBER_STREAM, _ORG_STREAM], config)

    assert not output.errors, f"the read failed: {output.errors}"
    assert {r.record.data["metric_date"] for r in output.records} == {day}


@pytest.mark.parametrize("now", ["2026-08-20T00:04:00Z", "2026-08-20T23:56:00Z"])
def test_a_sync_asks_for_no_day_after_yesterday_utc(http_mocker: HttpMocker, now: str) -> None:
    """claude.ai serves member activity through yesterday (UTC) and refuses today with a
    400 that fails the sync. On either side of the UTC day, the walk ends at yesterday."""
    for day in ("2026-08-18", "2026-08-19"):
        http_mocker.get(
            HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1, day)),
            _page([_member(1)], page=1, total=1, has_more=False),
        )
    config = ClaudeTeamConfigBuilder().with_start_date("2026-08-18").build()

    with freeze_time(now):
        output = read_streams(_CONNECTOR, [_MEMBER_STREAM, _ORG_STREAM], config)

    assert not output.errors, f"the read asked for a day the vendor does not serve yet: {output.errors}"
    assert {(r.record.stream, r.record.data["metric_date"]) for r in output.records} == {
        (_MEMBER_STREAM, "2026-08-18"),
        (_MEMBER_STREAM, "2026-08-19"),
        (_ORG_STREAM, "2026-08-18"),
        (_ORG_STREAM, "2026-08-19"),
    }


def test_a_day_the_vendor_refuses_as_before_its_floor_reads_as_empty(http_mocker: HttpMocker) -> None:
    """A floor the vendor moves later answers the days before it with a 400 naming the
    floor. Those days hold nothing, and the walk goes on to the days after them."""
    refused, served = "2026-03-01", "2026-03-02"
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1, refused)),
        _refused(f"Data is only available from {served} onwards."),
    )
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1, served)),
        _page([_member(1)], page=1, total=1, has_more=False),
    )
    config = ClaudeTeamConfigBuilder().with_start_date(refused).build()

    with freeze_time("2026-03-03T23:50:00Z"):
        output = read_streams(_CONNECTOR, [_MEMBER_STREAM, _ORG_STREAM], config)

    assert not output.errors, f"the read failed: {output.errors}"
    assert {(r.record.stream, r.record.data["metric_date"]) for r in output.records} == {
        (_MEMBER_STREAM, served),
        (_ORG_STREAM, served),
    }


def test_any_other_400_still_fails_the_read(http_mocker: HttpMocker) -> None:
    """Only the floor refusal is an empty day; a 400 for anything else is a broken request."""
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1)),
        _refused("page_size: Input should be less than or equal to 100"),
    )

    with freeze_time(_NOW):
        output = read_stream(_CONNECTOR, _MEMBER_STREAM, _config(), expecting_exception=True)

    assert output.records == []
    reason = output.errors[0].trace.error.message
    assert "page_size: Input should be less than or equal to 100" in reason, reason


@pytest.fixture
def no_backoff(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(time, "sleep", lambda *_: None)


@pytest.mark.parametrize(
    "body",
    [
        pytest.param("<html><body>Just a moment...</body></html>", id="an HTML page"),
        pytest.param(json.dumps({"total": 3, "page": 1, "has_more": False}), id="JSON without members"),
    ],
)
def test_a_200_without_a_member_list_fails_the_read(http_mocker: HttpMocker, no_backoff: None, body: str) -> None:
    """A 200 that is not the member list holds no records, and read as an empty day it
    would move the cursor past a day the vendor never served."""
    http_mocker.get(HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1)), HttpResponse(body=body, status_code=200))

    with freeze_time(_NOW):
        output = read_streams(_CONNECTOR, [_MEMBER_STREAM, _ORG_STREAM], _config(), expecting_exception=True)

    failed = {e.trace.error.stream_descriptor.name for e in output.errors if e.trace.error.stream_descriptor}
    assert failed == {_MEMBER_STREAM, _ORG_STREAM}, f"both streams must fail: {output.errors}"
    assert output.records == []


@pytest.mark.parametrize("status", [408, 409, 425, 429, 499, 500, 503, 520, 522, 524, 529, 599])
def test_a_transient_error_is_retried_before_the_member_list_check(
    http_mocker: HttpMocker, no_backoff: None, status: int
) -> None:
    """A throttled, overloaded or failed request carries no member list either, and the
    member-list check cannot see its status; it is retried, not failed."""
    overloaded = {"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1)),
        [
            HttpResponse(body=json.dumps(overloaded), status_code=status),
            _page([_member(1)], page=1, total=1, has_more=False),
        ],
    )

    with freeze_time(_NOW):
        output = read_stream(_CONNECTOR, _MEMBER_STREAM, _config())

    assert not output.errors, f"the retry must succeed: {output.errors}"
    assert _uuids(output) == [_member(1)["account_uuid"]]


@pytest.mark.parametrize(
    ("status", "names"), [pytest.param(401, "session key", id="401"), pytest.param(404, "claude_org_id", id="404")]
)
def test_a_refused_credential_or_route_fails_with_what_to_check(
    http_mocker: HttpMocker, status: int, names: str
) -> None:
    """A 401 or 404 is a configuration fault, and its message names the setting to check
    rather than claiming the answer was not the activity JSON."""
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1)),
        HttpResponse(body=json.dumps({"detail": "Not allowed"}), status_code=status),
    )

    with freeze_time(_NOW):
        output = read_stream(_CONNECTOR, _MEMBER_STREAM, _config(), expecting_exception=True)

    first = output.errors[0].trace.error
    assert (first.failure_type.value, names in first.message) == ("config_error", True), first.message
    assert output.records == []


def test_floor_text_in_an_html_page_never_reads_as_an_empty_day(http_mocker: HttpMocker, no_backoff: None) -> None:
    """Only the vendor's JSON error names its data floor; the same words in a page from
    the proxy's browser are no reason to skip the day."""
    html = "<html><body>This page is only available from a supported browser.</body></html>"
    http_mocker.get(HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1)), HttpResponse(body=html, status_code=200))

    with freeze_time(_NOW):
        output = read_streams(_CONNECTOR, [_MEMBER_STREAM, _ORG_STREAM], _config(), expecting_exception=True)

    failed = {e.trace.error.stream_descriptor.name for e in output.errors if e.trace.error.stream_descriptor}
    assert failed == {_MEMBER_STREAM, _ORG_STREAM}, f"both streams must fail: {output.errors}"
    assert output.records == []


def test_a_transient_status_naming_the_floor_is_retried(http_mocker: HttpMocker, no_backoff: None) -> None:
    """The retry filters run before the floor match, so a server error whose message
    happens to use the floor's words is retried rather than read as an empty day."""
    body = json.dumps({"error": {"message": "Analytics is only available from the primary region."}})
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1)),
        [HttpResponse(body=body, status_code=503), _page([_member(1)], page=1, total=1, has_more=False)],
    )

    with freeze_time(_NOW):
        output = read_stream(_CONNECTOR, _MEMBER_STREAM, _config())

    assert not output.errors, f"the retry must succeed: {output.errors}"
    assert _uuids(output) == [_member(1)["account_uuid"]]


def test_members_without_an_account_uuid_keep_a_row_each(http_mocker: HttpMocker) -> None:
    """A member is its account_uuid, else its email. Two members without a uuid on one
    page, read in the same second, keep a bronze row each instead of collapsing."""
    first = {**_member(1), "account_uuid": None, "email": " User1@Example.com"}
    second = {**_member(2), "account_uuid": None}
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_params(1)),
        _page([first, second], page=1, total=2, has_more=False),
    )

    with freeze_time(_NOW):
        output = read_stream(_CONNECTOR, _MEMBER_STREAM, _config())

    assert not output.errors, f"the read failed: {output.errors}"
    assert sorted(r.record.data["unique_key"] for r in output.records) == [
        f"test-tenant-test-source-{_DAY}-user1@example.com-{_NOW}",
        f"test-tenant-test-source-{_DAY}-user2@example.com-{_NOW}",
    ]
