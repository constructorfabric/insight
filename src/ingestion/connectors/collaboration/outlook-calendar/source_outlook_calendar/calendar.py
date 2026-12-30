"""`calendar_events`: each mailbox's calendar, followed with `calendarView/delta`.

A delta token keeps the date range it was made with, so each mailbox reads in rounds.
A round covers `calendar_days` finished days before its start and `AHEAD_DAYS` after
it. It starts with a full read of that range; later syncs ask only for the changes
since the previous one. When the range runs out, or Graph refuses the token, the
mailbox starts a new round.

Three kinds of rows, all keyed by mailbox and round:

- `event`: the current state of one event in that round;
- `removed`: the event left the calendar or the range (same key as its `event` row);
- `read`: the round's range and the day of its newest completed read. A round counts
  only once this row exists, so a read with no events still replaces the older round.
"""

from __future__ import annotations

import json
import logging
from collections.abc import Iterable, Iterator, Mapping, MutableMapping
from datetime import UTC, date, datetime, timedelta
from itertools import batched
from pathlib import Path
from typing import Any

from airbyte_cdk.models import FailureType, SyncMode
from airbyte_cdk.sources.streams import CheckpointMixin, Stream
from airbyte_cdk.utils.traced_exception import AirbyteTracedException
from pydantic import BaseModel, ConfigDict, ValidationError

from source_outlook_calendar.client import CALENDAR_PREFER, GRAPH_URL, GraphClient, GraphError, validated
from source_outlook_calendar.models import CalendarConfig, Event, Kind, Mailbox, Removal

logger = logging.getLogger("airbyte")

AHEAD_DAYS = 30
# The CDK sends the whole state (every mailbox's delta link) after each slice, so a slice holds many mailboxes.
MAILBOXES_PER_SLICE = 100
CURSOR = "synced_at"
# Answers to a stored delta link that mean "start again with a full read".
RESYNC_STATUSES = frozenset({400, 404, 410})
SERIES_MASTER = "seriesMaster"

_SCHEMA = Path(__file__).parent / "schemas" / "calendar_events.json"


def now() -> datetime:
    return datetime.now(UTC)


class Round(BaseModel):
    """What a mailbox needs to continue its round on the next sync."""

    model_config = ConfigDict(frozen=True)

    round_id: str
    range_start: date
    range_end: date
    delta_link: str


ACCESS_POLICY_MARKERS = ("AccessPolicy", "Access to OData is disabled")


def is_skipped_mailbox(error: GraphError) -> bool:
    """A mailbox Graph cannot or may not open: no mailbox, or an application access policy keeps it out."""
    if error.status == 404:
        return True
    return error.status == 403 and any(marker in error.message for marker in ACCESS_POLICY_MARKERS)


def other_invitees(event: Event, mailbox: Mailbox) -> int:
    """People invited besides the mailbox owner; rooms and equipment are not people."""
    own = {address.lower() for address in (mailbox.user_principal_name, mailbox.mail) if address}
    people = [attendee for attendee in event.attendees if attendee.type != "resource"]
    return sum(1 for attendee in people if (attendee.address or "").lower() not in own)


class CalendarEvents(Stream, CheckpointMixin):
    name = "calendar_events"
    primary_key = "unique_key"
    cursor_field = CURSOR
    source_defined_cursor = True

    def __init__(self, config: CalendarConfig, client: GraphClient) -> None:
        self._config = config
        self._client = client
        self._rounds: dict[str, dict[str, Any]] = {}

    @property
    def state(self) -> MutableMapping[str, Any]:
        return {"mailboxes": dict(self._rounds)}

    @state.setter
    def state(self, value: MutableMapping[str, Any]) -> None:
        self._rounds = dict((value or {}).get("mailboxes") or {})

    def get_json_schema(self) -> Mapping[str, Any]:
        return json.loads(_SCHEMA.read_text(encoding="utf-8"))

    def stream_slices(
        self, sync_mode: SyncMode, cursor_field: list[str] | None = None, stream_state: Mapping[str, Any] | None = None
    ) -> Iterable[Mapping[str, Any] | None]:
        mailboxes = list(self._mailboxes())
        listed = {mailbox.id for mailbox in mailboxes}
        for gone in set(self._rounds) - listed:
            del self._rounds[gone]

        for batch in batched(mailboxes, MAILBOXES_PER_SLICE):
            yield {"mailboxes": [mailbox.model_dump(by_alias=True) for mailbox in batch]}

    def read_records(
        self,
        sync_mode: SyncMode,
        cursor_field: list[str] | None = None,
        stream_slice: Mapping[str, Any] | None = None,
        stream_state: Mapping[str, Any] | None = None,
    ) -> Iterable[Mapping[str, Any]]:
        if stream_slice is None:
            return
        for raw in stream_slice["mailboxes"]:
            mailbox = Mailbox.model_validate(raw)
            try:
                yield from self._read_mailbox(mailbox, now())
            except GraphError as error:
                if not is_skipped_mailbox(error):
                    raise self._failure(mailbox, error) from error
                logger.info("Mailbox %s skipped: Graph answered %s %s", mailbox.id, error.status, error.code)
                self._rounds.pop(mailbox.id, None)

    def _mailboxes(self) -> Iterator[Mailbox]:
        try:
            yield from self._client.mailboxes()
        except GraphError as error:
            raise AirbyteTracedException(
                message=f"Listing users failed: {error}",
                internal_message=str(error),
                failure_type=FailureType.config_error if error.status in (401, 403) else FailureType.system_error,
            ) from error

    def _read_mailbox(self, mailbox: Mailbox, started: datetime) -> Iterator[Mapping[str, Any]]:
        current = self._saved_round(mailbox)
        if current is not None and started.date() < current.range_end:
            try:
                yield from self._continue(mailbox, current, started)
                return
            except GraphError as error:
                if error.status not in RESYNC_STATUSES:
                    raise
                logger.info(
                    "Mailbox %s starts a new round: Graph refused its delta link (%s %s)",
                    mailbox.id,
                    error.status,
                    error.code,
                )

        yield from self._start_round(mailbox, started)

    def _saved_round(self, mailbox: Mailbox) -> Round | None:
        saved = self._rounds.get(mailbox.id)
        if saved is None:
            return None
        try:
            return Round.model_validate(saved)
        except ValidationError:
            return None

    def _start_round(self, mailbox: Mailbox, started: datetime) -> Iterator[Mapping[str, Any]]:
        today = started.date()
        pending = Round(
            round_id=started.strftime("%Y%m%dT%H%M%SZ"),
            range_start=today - timedelta(days=self._config.calendar_days),
            range_end=today + timedelta(days=AHEAD_DAYS),
            delta_link="",
        )
        params = {
            "startDateTime": f"{pending.range_start.isoformat()}T00:00:00Z",
            "endDateTime": f"{pending.range_end.isoformat()}T00:00:00Z",
        }
        pages = self._client.pages(f"{GRAPH_URL}/users/{mailbox.id}/calendarView/delta", params, CALENDAR_PREFER)
        yield from self._apply(mailbox, pending, pages, started)

    def _continue(self, mailbox: Mailbox, current: Round, started: datetime) -> Iterator[Mapping[str, Any]]:
        pages = self._client.pages(current.delta_link, prefer=CALENDAR_PREFER)
        yield from self._apply(mailbox, current, pages, started)

    def _apply(
        self, mailbox: Mailbox, current: Round, pages: Iterator[dict[str, Any]], started: datetime
    ) -> Iterator[Mapping[str, Any]]:
        """Emit a round's changes, then its `read` row; the round is saved only after the last page."""
        delta_link = ""
        for page in pages:
            for item in page.get("value", []):
                record = self._record(mailbox, current, item, started)
                if record is not None:
                    yield record
            delta_link = page.get("@odata.deltaLink") or delta_link

        if not delta_link:
            raise GraphError(0, "noDeltaLink", "the last delta page carried no @odata.deltaLink")

        yield self._read_row(mailbox, current, started)
        self._rounds[mailbox.id] = current.model_copy(update={"delta_link": delta_link}).model_dump(mode="json")

    def _record(
        self, mailbox: Mailbox, current: Round, item: Mapping[str, Any], started: datetime
    ) -> Mapping[str, Any] | None:
        if "@removed" in item:
            removal = validated(Removal, item, "removed event")
            return self._row(mailbox, current, "removed", removal.id, started)

        event = validated(Event, item, "event")
        if event.type == SERIES_MASTER:
            return None
        return {
            **self._row(mailbox, current, "event", event.id, started),
            "iCalUId": event.i_cal_uid,
            "type": event.type,
            "start_time": event.start,
            "end_time": event.end,
            "isAllDay": event.is_all_day,
            "isCancelled": event.is_cancelled,
            "isOrganizer": event.is_organizer,
            "showAs": event.show_as,
            "response": event.response,
            "other_invitees": other_invitees(event, mailbox),
        }

    def _read_row(self, mailbox: Mailbox, current: Round, started: datetime) -> Mapping[str, Any]:
        return {**self._row(mailbox, current, "read", "read", started), "read_on": started.date().isoformat()}

    def _row(self, mailbox: Mailbox, current: Round, kind: Kind, key_part: str, started: datetime) -> dict[str, Any]:
        tenant = self._config.insight_tenant_id
        source = self._config.insight_source_id
        return {
            "unique_key": f"{tenant}-{source}-{mailbox.id}-{current.round_id}-{key_part}",
            "insight_tenant_id": tenant,
            "insight_source_id": source,
            "kind": kind,
            "user_id": mailbox.id,
            "userPrincipalName": mailbox.user_principal_name,
            "round_id": current.round_id,
            "range_start": current.range_start.isoformat(),
            "range_end": current.range_end.isoformat(),
            "id": None if kind == "read" else key_part,
            CURSOR: started.isoformat(),
        }

    def _failure(self, mailbox: Mailbox, error: GraphError) -> AirbyteTracedException:
        if error.status in (401, 403):
            message = (
                f"Graph denied the calendar of mailbox {mailbox.id} ({error.code}) although the app holds "
                "a calendar permission. Examine Exchange RBAC for Applications scoping."
            )
            return AirbyteTracedException(
                message=message, internal_message=str(error), failure_type=FailureType.config_error
            )
        return AirbyteTracedException(
            message=f"Reading the calendar of mailbox {mailbox.id} failed: {error.status} {error.code}",
            internal_message=str(error),
            failure_type=FailureType.system_error,
        )
