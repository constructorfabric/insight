"""Microsoft 365 calendars — Airbyte source connector entry point.

Python CDK rather than a declarative manifest: `calendarView/delta` hands back one
delta link per mailbox, and the next sync must continue from it. A manifest cursor
holds a datetime, not a link per partition.

The app's calendar permission decides whether calendars are read. Each sync reads
the `roles` claim of the app token first. Without a calendar role the sync reads
nothing, says so in the log and succeeds.
"""

from __future__ import annotations

import json
import logging
import sys
from collections.abc import Iterator, Mapping
from pathlib import Path
from typing import Any

from airbyte_cdk.models import (
    AirbyteConnectionStatus,
    AirbyteMessage,
    AirbyteStateMessage,
    ConfiguredAirbyteCatalog,
    ConnectorSpecification,
    FailureType,
    Status,
)
from airbyte_cdk.sources import AbstractSource
from airbyte_cdk.sources.streams import Stream
from airbyte_cdk.utils.traced_exception import AirbyteTracedException
from pydantic import ValidationError

from source_outlook_calendar.calendar import CalendarEvents
from source_outlook_calendar.client import GraphClient, GraphError
from source_outlook_calendar.models import CALENDAR_ROLES, CalendarConfig, describe

logger = logging.getLogger("airbyte")

_PACKAGE = Path(__file__).parent

NO_ROLE_MESSAGE = (
    "Calendars are not read: the app holds no Calendars.ReadBasic.All, Calendars.Read or "
    "Calendars.ReadWrite application role. Grant one with admin consent to read calendars."
)


def _config(config: Mapping[str, Any]) -> CalendarConfig:
    try:
        return CalendarConfig.model_validate(config)
    except ValidationError as error:
        message = f"Invalid config: {describe(error)}"
        raise AirbyteTracedException(
            message=message, internal_message=message, failure_type=FailureType.config_error
        ) from None


def _calendar_granted(client: GraphClient) -> bool:
    try:
        roles = client.roles()
    except GraphError as error:
        kind = FailureType.config_error if 400 <= error.status < 500 else FailureType.system_error
        raise AirbyteTracedException(
            message=f"The app token request failed: {error.status} {error.code}",
            internal_message=str(error),
            failure_type=kind,
        ) from error
    return bool(roles & CALENDAR_ROLES)


class SourceOutlookCalendar(AbstractSource):
    def spec(self, logger: Any) -> ConnectorSpecification:
        return ConnectorSpecification(**json.loads((_PACKAGE / "spec.json").read_text(encoding="utf-8")))

    def check(self, logger: Any, config: Mapping[str, Any]) -> AirbyteConnectionStatus:
        ok, message = self.check_connection(logger, config)
        return AirbyteConnectionStatus(status=Status.SUCCEEDED if ok else Status.FAILED, message=message)

    def check_connection(self, logger: Any, config: Mapping[str, Any]) -> tuple[bool, Any | None]:
        """Pass when the app gets a token; report whether it may read calendars."""
        try:
            granted = _calendar_granted(GraphClient(_config(config)))
        except AirbyteTracedException as error:
            if error.failure_type != FailureType.config_error:
                raise
            return False, error.message
        return True, "Calendars are read." if granted else NO_ROLE_MESSAGE

    def streams(self, config: Mapping[str, Any]) -> list[Stream]:
        parsed = _config(config)
        return [CalendarEvents(parsed, GraphClient(parsed))]

    def read(
        self,
        logger: logging.Logger,
        config: Mapping[str, Any],
        catalog: ConfiguredAirbyteCatalog,
        state: list[AirbyteStateMessage] | None = None,
    ) -> Iterator[AirbyteMessage]:
        if not _calendar_granted(GraphClient(_config(config))):
            logger.warning(NO_ROLE_MESSAGE)
            return
        yield from super().read(logger, config, catalog, state)


def main() -> None:
    from airbyte_cdk.entrypoint import launch

    launch(SourceOutlookCalendar(), sys.argv[1:])
