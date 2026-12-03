"""Mock-server tests for the `joined_meetings` stream (external meetings)."""

from __future__ import annotations

import json
from datetime import date, timedelta

import freezegun
from config import API_URL, FROZEN_NOW, ZoomConfigBuilder, mock_token
from connector_tests import HttpMocker, HttpRequest, HttpResponse, assert_records_conform, load_fixture, read_stream

_STREAM = "joined_meetings"
_CONNECTOR = "collaboration/zoom-joined"
_USERS_URL = f"{API_URL}/users"
_USERS_PARAMS = {"status": "active", "page_size": "100"}


def _slices(start: date, end: date, step_days: int = 28) -> list[tuple[str, str]]:
    slices = []
    while start <= end:
        slice_end = min(start + timedelta(days=step_days - 1), end)
        slices.append((start.isoformat(), slice_end.isoformat()))
        start = slice_end + timedelta(days=1)
    return slices


_SLICES = _slices(date(2026, 6, 1), date(2026, 7, 1))


def _report_url(user_id: str) -> str:
    return f"{API_URL}/report/users/{user_id}/meetings"


def _report_params(from_date: str, to_date: str) -> dict:
    return {"type": "pastJoined", "page_size": "100", "from": from_date, "to": to_date}


def _page(key: str, items: list[dict], next_token: str | None = None) -> HttpResponse:
    body: dict = {key: items}
    if next_token:
        body["next_page_token"] = next_token
    return HttpResponse(body=json.dumps(body), status_code=200)


def _external(**overrides: object) -> dict:
    return load_fixture(__file__, "joined_meeting.json", **overrides)


def _internal(**overrides: object) -> dict:
    return _external(
        uuid="int-uuid-1==", host_id="host-1", start_time="2026-06-15 10:00:00", topic="Weekly Sync", **overrides
    )


def _mock_users(http_mocker: HttpMocker, user_ids: list[str]) -> None:
    users = [load_fixture(__file__, "user.json", id=user_id) for user_id in user_ids]
    http_mocker.get(HttpRequest(_USERS_URL, query_params=_USERS_PARAMS), _page("users", users))


def _mock_reports(http_mocker: HttpMocker, user_id: str, served: dict[str, HttpResponse]) -> None:
    """Mock every slice for one user; slices not in `served` are empty."""
    for from_date, to_date in _SLICES:
        http_mocker.get(
            HttpRequest(_report_url(user_id), query_params=_report_params(from_date, to_date)),
            served.get(from_date, _page("meetings", [])),
        )


_JUNE_SLICE = _SLICES[0][0]


@freezegun.freeze_time(FROZEN_NOW)
def test_only_meetings_hosted_in_another_account_are_kept(http_mocker: HttpMocker) -> None:
    config = ZoomConfigBuilder().build()
    mock_token(http_mocker)
    _mock_users(http_mocker, ["usr-1"])
    _mock_reports(http_mocker, "usr-1", {_JUNE_SLICE: _page("meetings", [_external(), _internal()])})

    output = read_stream(_CONNECTOR, _STREAM, config)

    assert not output.errors
    assert [r.record.data["uuid"] for r in output.records] == ["ext-uuid-1=="]


@freezegun.freeze_time(FROZEN_NOW)
def test_record_keeps_only_the_attendance_of_our_user(http_mocker: HttpMocker) -> None:
    config = ZoomConfigBuilder().build()
    mock_token(http_mocker)
    _mock_users(http_mocker, ["usr-1"])
    _mock_reports(http_mocker, "usr-1", {_JUNE_SLICE: _page("meetings", [_external(topic="Customer call")])})

    output = read_stream(_CONNECTOR, _STREAM, config)

    rec = output.records[0].record.data
    assert set(rec) == {
        "uuid",
        "id",
        "user_id",
        "user_email",
        "join_time",
        "leave_time",
        "insight_tenant_id",
        "insight_source_id",
        "unique_key",
    }, f"should store only attendance fields: {sorted(rec)}"
    assert rec["user_id"] == "usr-1"
    assert rec["unique_key"] == (
        f"{config['insight_tenant_id']}-{config['insight_source_id']}-ext-uuid-1==-usr-1-06/15/2026 10:01"
    )
    assert_records_conform(output.records, _CONNECTOR, _STREAM)


@freezegun.freeze_time(FROZEN_NOW)
def test_every_active_user_is_read_and_pages_are_followed(http_mocker: HttpMocker) -> None:
    config = ZoomConfigBuilder().build()
    mock_token(http_mocker)
    _mock_users(http_mocker, ["usr-1", "usr-2"])
    http_mocker.get(
        HttpRequest(_report_url("usr-1"), query_params={**_report_params(*_SLICES[0]), "next_page_token": "p2"}),
        _page("meetings", [_external(uuid="ext-uuid-2==", join_time="06/16/2026 09:00")]),
    )
    _mock_reports(http_mocker, "usr-1", {_JUNE_SLICE: _page("meetings", [_external()], next_token="p2")})
    _mock_reports(http_mocker, "usr-2", {_JUNE_SLICE: _page("meetings", [_external(user_email="bob@example.com")])})

    output = read_stream(_CONNECTOR, _STREAM, config)

    assert not output.errors
    assert sorted((r.record.data["user_id"], r.record.data["uuid"]) for r in output.records) == [
        ("usr-1", "ext-uuid-1=="),
        ("usr-1", "ext-uuid-2=="),
        ("usr-2", "ext-uuid-1=="),
    ]


@freezegun.freeze_time(FROZEN_NOW)
def test_a_user_without_a_report_does_not_stop_the_sync(http_mocker: HttpMocker) -> None:
    config = ZoomConfigBuilder().build()
    mock_token(http_mocker)
    _mock_users(http_mocker, ["usr-gone", "usr-1"])
    _mock_reports(
        http_mocker,
        "usr-gone",
        {
            from_date: HttpResponse(body=json.dumps({"code": 1001, "message": "User does not exist."}), status_code=404)
            for from_date, _ in _SLICES
        },
    )
    _mock_reports(http_mocker, "usr-1", {_JUNE_SLICE: _page("meetings", [_external()])})

    output = read_stream(_CONNECTOR, _STREAM, config)

    assert not output.errors
    assert [r.record.data["user_id"] for r in output.records] == ["usr-1"]


@freezegun.freeze_time(FROZEN_NOW)
def test_next_sync_reads_from_the_saved_cursor_minus_the_lookback(http_mocker: HttpMocker) -> None:
    config = ZoomConfigBuilder().build()
    mock_token(http_mocker)
    _mock_users(http_mocker, ["usr-1"])
    _mock_reports(http_mocker, "usr-1", {_JUNE_SLICE: _page("meetings", [_external()])})
    first = read_stream(_CONNECTOR, _STREAM, config)
    state = [m.state for m in first.state_messages][-1:]

    resume_mocker = HttpMocker()
    with resume_mocker:
        mock_token(resume_mocker)
        _mock_users(resume_mocker, ["usr-1"])
        resume_mocker.get(
            HttpRequest(_report_url("usr-1"), query_params=_report_params("2026-06-08", "2026-07-01")),
            _page("meetings", [_external(uuid="ext-uuid-2==", join_time="06/20/2026 09:00")]),
        )

        second = read_stream(_CONNECTOR, _STREAM, config, state=state)

        assert not second.errors
        assert [r.record.data["uuid"] for r in second.records] == ["ext-uuid-2=="]


@freezegun.freeze_time(FROZEN_NOW)
def test_a_rate_limit_ends_the_users_read_without_a_retry(http_mocker: HttpMocker) -> None:
    """A retry waits minutes and keeps the sync open; the next hourly sync reads the user again."""
    config = ZoomConfigBuilder().build()
    mock_token(http_mocker)
    _mock_users(http_mocker, ["usr-limited", "usr-1"])
    _mock_reports(
        http_mocker,
        "usr-limited",
        {
            from_date: HttpResponse(body=json.dumps({"code": 429, "message": "Too many requests."}), status_code=429)
            for from_date, _ in _SLICES
        },
    )
    _mock_reports(http_mocker, "usr-1", {_JUNE_SLICE: _page("meetings", [_external()])})

    output = read_stream(_CONNECTOR, _STREAM, config)

    assert output.errors, "should report the rate limit as a failed sync"
    assert [r.record.data["user_id"] for r in output.records] == ["usr-1"]
