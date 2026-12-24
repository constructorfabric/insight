"""Shared helpers: the app token, Graph's answers and a protocol read through the CDK entrypoint."""

from __future__ import annotations

import base64
import json
from datetime import UTC, datetime
from typing import Any
from urllib.parse import urlencode

import pytest
import requests_mock as rm
from airbyte_cdk.models import (
    AirbyteStateBlob,
    AirbyteStateMessage,
    AirbyteStateType,
    AirbyteStreamState,
    StreamDescriptor,
    SyncMode,
)
from airbyte_cdk.test.catalog_builder import CatalogBuilder
from airbyte_cdk.test.entrypoint_wrapper import EntrypointOutput, read
from source_outlook_calendar import calendar as calendar_module
from source_outlook_calendar import client as client_module
from source_outlook_calendar.client import GRAPH_URL, LOGIN_URL
from source_outlook_calendar.source import SourceOutlookCalendar

NOW = datetime(2026, 7, 1, 2, 30, tzinfo=UTC)
ROUND_ID = "20260701T023000Z"
RANGE = {"startDateTime": "2026-06-24T00:00:00Z", "endDateTime": "2026-07-31T00:00:00Z"}

CONFIG: dict[str, Any] = {
    "insight_tenant_id": "test-tenant",
    "insight_source_id": "m365-test",
    "azure_tenant_id": "test-azure-tenant",
    "azure_client_id": "test-client",
    "azure_client_secret": "test-secret",
}

CALENDAR_ROLES = ("Reports.Read.All", "User.Read.All", "Calendars.ReadBasic.All")
NO_CALENDAR_ROLES = ("Reports.Read.All", "User.Read.All")

ALICE = {
    "id": "00000000-0000-0000-0000-0000000000a1",
    "userPrincipalName": "alice@example.com",
    "mail": "Alice@Example.com",
}
BOB = {"id": "00000000-0000-0000-0000-0000000000b2", "userPrincipalName": "bob@example.com", "mail": "bob@example.com"}

TOKEN_URL = f"{LOGIN_URL}/test-azure-tenant/oauth2/v2.0/token"
USERS_URL = f"{GRAPH_URL}/users"


@pytest.fixture(autouse=True)
def waits(monkeypatch: pytest.MonkeyPatch) -> list[float]:
    """Freeze the clock and record every retry wait instead of sleeping."""
    recorded: list[float] = []
    monkeypatch.setattr(calendar_module, "now", lambda: NOW)
    monkeypatch.setattr(client_module.time, "sleep", recorded.append)
    return recorded


@pytest.fixture
def graph() -> rm.Mocker:
    with rm.Mocker() as mocker:
        yield mocker


def app_token(roles: tuple[str, ...], app_name: str = "Synthetic App") -> str:
    """An unsigned app-only JWT whose payload carries the granted application roles."""
    header, payload = (
        base64.urlsafe_b64encode(part).decode().rstrip("=")
        for part in (b'{"alg":"none"}', json.dumps({"app_displayname": app_name, "roles": list(roles)}).encode())
    )
    return f"{header}.{payload}.signature"


def mock_token(graph: rm.Mocker, roles: tuple[str, ...] = CALENDAR_ROLES, app_name: str = "Synthetic App") -> None:
    graph.post(TOKEN_URL, json={"access_token": app_token(roles, app_name), "expires_in": 3600})


def mock_users(graph: rm.Mocker, *users: dict[str, Any]) -> None:
    graph.get(USERS_URL, json={"value": list(users)})


def delta_url(user: dict[str, Any], query: dict[str, str] | None = None) -> str:
    return f"{GRAPH_URL}/users/{user['id']}/calendarView/delta?{urlencode(query or RANGE)}"


def delta_link(user: dict[str, Any], token: str = "next") -> str:
    return f"{GRAPH_URL}/users/{user['id']}/calendarView/delta?$deltatoken={token}"


def page(values: list[dict[str, Any]], final_link: str | None = None, next_link: str | None = None) -> dict[str, Any]:
    body: dict[str, Any] = {"value": values}
    if next_link:
        body["@odata.nextLink"] = next_link
    else:
        body["@odata.deltaLink"] = final_link or "https://graph.microsoft.com/v1.0/delta-link-not-set"
    return body


def event(event_id: str = "AAMkAGI-event-1", **overrides: Any) -> dict[str, Any]:
    """A delta event as Graph sends it: with the fields the connector must never keep."""
    body: dict[str, Any] = {
        "id": event_id,
        "iCalUId": f"ical-{event_id}",
        "type": "singleInstance",
        "subject": "Synthetic subject",
        "location": {"displayName": "Synthetic room"},
        "organizer": {"emailAddress": {"address": "organizer@example.com"}},
        "onlineMeetingUrl": "https://example.com/meeting",
        "start": {"dateTime": "2026-06-29T09:00:00.0000000", "timeZone": "UTC"},
        "end": {"dateTime": "2026-06-29T09:30:00.0000000", "timeZone": "UTC"},
        "isAllDay": False,
        "isCancelled": False,
        "isOrganizer": False,
        "showAs": "busy",
        "responseStatus": {"response": "accepted", "time": "2026-06-20T10:00:00Z"},
        "attendees": [
            {"type": "required", "emailAddress": {"address": "ALICE@example.com"}},
            {"type": "required", "emailAddress": {"address": "colleague@example.com"}},
            {"type": "optional", "emailAddress": {"address": "partner@example.org"}},
            {"type": "resource", "emailAddress": {"address": "room@example.com"}},
        ],
    }
    body.update(overrides)
    return body


def removed(event_id: str) -> dict[str, Any]:
    return {"@odata.type": "#microsoft.graph.event", "id": event_id, "@removed": {"reason": "deleted"}}


def saved_state(rounds: dict[str, dict[str, Any]]) -> list[AirbyteStateMessage]:
    return [
        AirbyteStateMessage(
            type=AirbyteStateType.STREAM,
            stream=AirbyteStreamState(
                stream_descriptor=StreamDescriptor(name="calendar_events"),
                stream_state=AirbyteStateBlob(mailboxes=rounds),
            ),
        )
    ]


def run(
    config: dict[str, Any] | None = None,
    state: list[AirbyteStateMessage] | None = None,
    expecting_exception: bool = False,
) -> EntrypointOutput:
    catalog = CatalogBuilder().with_stream("calendar_events", SyncMode.incremental).build()
    return read(SourceOutlookCalendar(), config or CONFIG, catalog, state, expecting_exception)


def records(output: EntrypointOutput) -> list[dict[str, Any]]:
    return [message.record.data for message in output.records]


def final_rounds(output: EntrypointOutput) -> dict[str, Any]:
    last = output.state_messages[-1].state.stream.stream_state
    return last.__dict__.get("mailboxes", {})
