"""Shapes of what reaches the connector from outside: its config, the app token and Graph's answers.

Each Graph model declares only the fields the connector reads. Subjects, bodies,
locations, organizers and invitee addresses arrive in a delta page, because
`calendarView/delta` ignores `$select`; no model declares them, so no record carries them.
"""

from __future__ import annotations

import base64
import json
from typing import Annotated, Literal

from pydantic import AliasPath, BaseModel, ConfigDict, Field, SecretStr, ValidationError

NonBlank = Annotated[str, Field(pattern=r"\S")]

CALENDAR_ROLES = frozenset({"Calendars.ReadBasic.All", "Calendars.Read", "Calendars.ReadWrite"})


class CalendarConfig(BaseModel):
    model_config = ConfigDict(frozen=True)

    insight_tenant_id: NonBlank
    insight_source_id: NonBlank
    azure_tenant_id: NonBlank
    azure_client_id: NonBlank
    azure_client_secret: SecretStr
    calendar_days: int = Field(default=7, ge=1, le=30)


class TokenAnswer(BaseModel):
    model_config = ConfigDict(frozen=True)

    access_token: str
    expires_in: int = 3600


class TokenClaims(BaseModel):
    model_config = ConfigDict(frozen=True)

    roles: tuple[str, ...] = ()


def token_roles(access_token: str) -> frozenset[str]:
    """The application roles the token grants, read from its unverified JWT payload."""
    parts = access_token.split(".")
    if len(parts) != 3:
        return frozenset()
    payload = parts[1] + "=" * (-len(parts[1]) % 4)
    try:
        claims = TokenClaims.model_validate(json.loads(base64.urlsafe_b64decode(payload)))
    except (ValueError, ValidationError):
        return frozenset()
    return frozenset(claims.roles)


class Mailbox(BaseModel):
    """One enabled user of the tenant, as `/users` lists it."""

    model_config = ConfigDict(frozen=True)

    id: NonBlank
    user_principal_name: str | None = Field(default=None, alias="userPrincipalName")
    mail: str | None = None


class EmailAddress(BaseModel):
    model_config = ConfigDict(frozen=True)

    address: str | None = None


class Attendee(BaseModel):
    model_config = ConfigDict(frozen=True)

    type: str | None = None
    address: str | None = Field(default=None, validation_alias=AliasPath("emailAddress", "address"))


class Event(BaseModel):
    """One event of a delta page. Times are UTC: the request asks for `outlook.timezone="UTC"`."""

    model_config = ConfigDict(frozen=True)

    id: NonBlank
    i_cal_uid: str | None = Field(default=None, alias="iCalUId")
    type: str | None = None
    start: str | None = Field(default=None, validation_alias=AliasPath("start", "dateTime"))
    end: str | None = Field(default=None, validation_alias=AliasPath("end", "dateTime"))
    is_all_day: bool | None = Field(default=None, alias="isAllDay")
    is_cancelled: bool | None = Field(default=None, alias="isCancelled")
    is_organizer: bool | None = Field(default=None, alias="isOrganizer")
    show_as: str | None = Field(default=None, alias="showAs")
    response: str | None = Field(default=None, validation_alias=AliasPath("responseStatus", "response"))
    attendees: tuple[Attendee, ...] = ()


class Removal(BaseModel):
    """An `@removed` entry: the event left the range or the calendar."""

    model_config = ConfigDict(frozen=True)

    id: NonBlank


Kind = Literal["event", "removed", "read"]


def describe(error: ValidationError) -> str:
    """Field paths and error types only: a value may be a secret or a person's address."""
    return "; ".join(
        f"{'.'.join(str(part) for part in item['loc'])}: {item['type']}"
        for item in error.errors(include_input=False, include_url=False)
    )
