"""Each per-member stream and its envelope stream leave the same cursor where they can.

The staging completeness gates admit a day's member rows only when the same read
stored the envelope that vouches for them. The two streams keep separate cursors
and each re-reads its own lookback window from them, so once they part, a day is
re-read by one stream without the other.

For Claude Code that re-read is held back for good, so the cursors must agree. For
member activity a one-sided re-read is never admitted, so an older admitted read
stands; a day with none stays withheld until both streams read it in one sync.
They still agree on an empty day and when a later page of a walk keeps failing,
since both streams walk the same pages. They part on a day whose envelope counts
members the vendor does not return, since that envelope is kept so the day is
reported and the member stream has no row to move its cursor, and when one
stream's request fails while the other's succeeds.
"""

from __future__ import annotations

import json
import time
from collections.abc import Callable
from dataclasses import dataclass

import pytest
from airbyte_cdk.models import SyncMode
from airbyte_cdk.test.state_builder import StateBuilder
from config import MEMBER_ACTIVITY_URL, METRICS_URL, ORG_ID, ClaudeTeamConfigBuilder
from connector_tests import HttpMocker, HttpRequest, HttpResponse, load_fixture, read_streams
from freezegun import freeze_time

_CONNECTOR = "ai/claude-team"
_WORKED_DAY = "2026-08-18"
_EMPTY_DAY = "2026-08-19"
_PEOPLE = ["a@example.com", "b@example.com"]


def _code_metrics_envelope(day: str, emails: list[str]) -> HttpResponse:
    body = load_fixture(__file__, "code_metrics_page.json")
    body["organization_id"] = ORG_ID
    body["start_date"] = day
    body["end_date"] = day
    body["total_users"] = len(emails)
    body["users"] = [load_fixture(__file__, "code_metrics_user.json", email=e, total_lines_accepted=10) for e in emails]
    body["pagination"] = {"limit": 200, "offset": 0, "total": len(emails), "has_next": False}
    return HttpResponse(body=json.dumps(body), status_code=200)


def _mock_code_metrics_day(http_mocker: HttpMocker, day: str, emails: list[str]) -> None:
    base = {
        "organization_uuid": ORG_ID,
        "customer_type": "claude_ai",
        "subscription_type": "team",
        "start_date": day,
        "end_date": day,
    }
    users = base | {"sort_by": "total_lines_accepted", "sort_order": "desc", "limit": "200"}
    http_mocker.get(HttpRequest(METRICS_URL, query_params=users), _code_metrics_envelope(day, emails))
    http_mocker.get(HttpRequest(METRICS_URL, query_params=base | {"limit": "1"}), _code_metrics_envelope(day, emails))


def _member_activity_params(day: str, page: int = 1) -> dict[str, str]:
    return {
        "sort": "days_active",
        "order": "desc",
        "page": str(page),
        "page_size": "100",
        "start_date": day,
        "end_date": day,
    }


def _member_activity_page(day: str, emails: list[str], *, total: int, has_more: bool = False) -> HttpResponse:
    members = [
        load_fixture(__file__, "member_activity_user.json", account_uuid=f"00000000-0000-4000-8000-{i:012d}", email=e)
        for i, e in enumerate(emails, start=1)
    ]
    body = load_fixture(
        __file__, "member_activity_page.json", members=members, total=total, has_more=has_more, data_as_of=day
    )
    return HttpResponse(body=json.dumps(body))


def _mock_member_activity_day(http_mocker: HttpMocker, day: str, emails: list[str]) -> None:
    # Both streams send this one request, so the mock answers it as often as asked.
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_member_activity_params(day)),
        _member_activity_page(day, emails, total=len(emails)),
    )


@dataclass(frozen=True)
class _Pair:
    member: str
    envelope: str
    mock_day: Callable[[HttpMocker, str, list[str]], None]
    reads_empty_day_at: str


_PAIRS = [
    _Pair(
        "claude_team_code_metrics", "claude_team_code_metrics_org", _mock_code_metrics_day, f"{_EMPTY_DAY}T00:05:00Z"
    ),
    _Pair(
        "claude_team_member_activity",
        "claude_team_member_activity_org",
        _mock_member_activity_day,
        "2026-08-20T00:05:00Z",
    ),
]


def _final_cursor(output, stream: str) -> dict:
    states = [
        m.state.stream.stream_state for m in output.state_messages if m.state.stream.stream_descriptor.name == stream
    ]
    assert states, f"{stream} emitted no state"
    return states[-1].__dict__


def _read_across_midnight(http_mocker: HttpMocker, pair: _Pair):
    pair.mock_day(http_mocker, _WORKED_DAY, _PEOPLE)
    pair.mock_day(http_mocker, _EMPTY_DAY, [])
    config = ClaudeTeamConfigBuilder().with_start_date(_WORKED_DAY).build()

    with freeze_time(pair.reads_empty_day_at):
        return read_streams(_CONNECTOR, [pair.member, pair.envelope], config)


@pytest.mark.parametrize("pair", _PAIRS, ids=[p.member for p in _PAIRS])
def test_a_day_with_no_people_moves_neither_cursor_ahead_of_the_other(http_mocker: HttpMocker, pair: _Pair) -> None:
    """A read just after midnight asks for the newest day the stream reads, still
    empty: today for Claude Code, yesterday (UTC) for member activity. The vendor
    answers it with an envelope and no members, and both streams must leave the
    same cursor behind, or the next read re-reads members for a day it no longer
    re-reads the envelope for."""
    output = _read_across_midnight(http_mocker, pair)

    assert not output.errors, f"the read failed: {output.errors}"
    assert _final_cursor(output, pair.member) == _final_cursor(output, pair.envelope)


@pytest.mark.parametrize("pair", _PAIRS, ids=[p.member for p in _PAIRS])
def test_an_empty_day_stores_no_envelope(http_mocker: HttpMocker, pair: _Pair) -> None:
    """An envelope for a day with nobody on it has no member rows to vouch for, and
    storing it is what advances the envelope cursor past the member cursor."""
    output = _read_across_midnight(http_mocker, pair)

    envelope_days = [r.record.data["metric_date"] for r in output.records if r.record.stream == pair.envelope]
    assert not output.errors, f"the read failed: {output.errors}"
    assert envelope_days == [_WORKED_DAY]


def test_a_failure_on_a_later_page_stops_both_member_activity_streams_on_that_day(
    http_mocker: HttpMocker, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Both streams walk the same pages, so a page that keeps failing fails both on the
    same day, and neither cursor moves past a day the other still owes."""
    monkeypatch.setattr(time, "sleep", lambda *_: None)
    saved, failing, after = "2026-08-17", "2026-08-18", "2026-08-19"
    for day in (saved, after):
        _mock_member_activity_day(http_mocker, day, _PEOPLE)
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_member_activity_params(failing)),
        _member_activity_page(failing, _PEOPLE, total=3, has_more=True),
    )
    http_mocker.get(
        HttpRequest(MEMBER_ACTIVITY_URL, query_params=_member_activity_params(failing, page=2)),
        HttpResponse(body="{}", status_code=500),
    )
    streams = ["claude_team_member_activity", "claude_team_member_activity_org"]
    state = StateBuilder()
    for stream in streams:
        state = state.with_stream_state(stream, {"metric_date": saved})
    config = ClaudeTeamConfigBuilder().with_start_date(saved).build()

    with freeze_time("2026-08-20T23:50:00Z"):
        output = read_streams(
            _CONNECTOR, streams, config, state=state.build(), sync_mode=SyncMode.incremental, expecting_exception=True
        )

    failed = {e.trace.error.stream_descriptor.name for e in output.errors if e.trace.error.stream_descriptor}
    assert failed == set(streams), f"both streams must fail on the page: {output.errors}"
    cursors = [_final_cursor(output, stream) for stream in streams]
    assert cursors == [{"metric_date": saved}] * 2
