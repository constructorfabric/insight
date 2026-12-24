"""Microsoft Graph over `requests`: the app token, retries and pages."""

from __future__ import annotations

import logging
import time
from collections.abc import Iterator, Mapping
from typing import Any

import requests
from pydantic import BaseModel, ValidationError

from source_outlook_calendar.models import CalendarConfig, Mailbox, TokenAnswer, describe, token_roles

logger = logging.getLogger("airbyte")

GRAPH_URL = "https://graph.microsoft.com/v1.0"
LOGIN_URL = "https://login.microsoftonline.com"
TIMEOUT_SECS = 60
MAX_ATTEMPTS = 6
BACKOFF_SECS = 2.0
MAX_WAIT_SECS = 120.0
TOKEN_MARGIN_SECS = 300
PAGE_SIZE = 100
RETRIED_STATUSES = frozenset({429, 500, 502, 503, 504})
CALENDAR_PREFER = f'outlook.timezone="UTC", odata.maxpagesize={PAGE_SIZE}'


class GraphError(Exception):
    """A Graph answer the client does not retry: its status, error code and message."""

    def __init__(self, status: int, code: str, message: str) -> None:
        super().__init__(f"Graph answered {status} {code}: {message}")
        self.status = status
        self.code = code
        self.message = message


def _graph_error(response: requests.Response) -> GraphError:
    """Graph nests `{"error": {"code", "message"}}`; the token endpoint sends `error` and `error_description`."""
    try:
        body = response.json()
    except ValueError:
        body = {}
    error = body.get("error") if isinstance(body, dict) else None
    if isinstance(error, dict):
        return GraphError(response.status_code, str(error.get("code") or ""), str(error.get("message") or ""))
    return GraphError(
        response.status_code,
        str(error or ""),
        str(body.get("error_description") or "") if isinstance(body, dict) else "",
    )


def validated[Model: BaseModel](model: type[Model], data: Any, what: str) -> Model:
    """Parse a Graph answer; a failure names fields and error types, never the values."""
    try:
        return model.model_validate(data)
    except ValidationError as error:
        raise GraphError(0, "invalidAnswer", f"{what}: {describe(error)}") from None


def _wait(response: requests.Response | None, attempt: int) -> float:
    retry_after = response.headers.get("Retry-After") if response is not None else None
    if retry_after and retry_after.isdigit():
        return min(float(retry_after), MAX_WAIT_SECS)
    return min(BACKOFF_SECS * 2**attempt, MAX_WAIT_SECS)


class GraphClient:
    def __init__(self, config: CalendarConfig) -> None:
        self._config = config
        self._session = requests.Session()
        self._token: str | None = None
        self._token_until = 0.0

    def token(self) -> str:
        if self._token and time.monotonic() < self._token_until:
            return self._token

        response = self._session.post(
            f"{LOGIN_URL}/{self._config.azure_tenant_id}/oauth2/v2.0/token",
            data={
                "grant_type": "client_credentials",
                "client_id": self._config.azure_client_id,
                "client_secret": self._config.azure_client_secret.get_secret_value(),
                "scope": "https://graph.microsoft.com/.default",
            },
            timeout=TIMEOUT_SECS,
        )
        if not response.ok:
            raise _graph_error(response)

        answer = validated(TokenAnswer, response.json(), "token answer")
        self._token = answer.access_token
        self._token_until = time.monotonic() + max(answer.expires_in - TOKEN_MARGIN_SECS, 0)
        return self._token

    def roles(self) -> frozenset[str]:
        return token_roles(self.token())

    def get(self, url: str, params: Mapping[str, str] | None = None, prefer: str | None = None) -> dict[str, Any]:
        """One GET, retried on throttling and server errors; any other failure raises GraphError."""
        response: requests.Response | None = None
        for attempt in range(MAX_ATTEMPTS):
            headers = {"Authorization": f"Bearer {self.token()}"}
            if prefer:
                headers["Prefer"] = prefer
            try:
                response = self._session.get(url, params=params, headers=headers, timeout=TIMEOUT_SECS)
            except (requests.ConnectionError, requests.Timeout):
                response = None
            else:
                if response.status_code == 401 and attempt == 0:
                    self._token = None
                    continue
                if response.status_code not in RETRIED_STATUSES:
                    break

            if attempt + 1 < MAX_ATTEMPTS:
                time.sleep(_wait(response, attempt))

        if response is None:
            raise GraphError(0, "connectionFailed", f"no answer from {url.split('?')[0]}")
        if not response.ok:
            raise _graph_error(response)
        return response.json()

    def pages(
        self, url: str, params: Mapping[str, str] | None = None, prefer: str | None = None
    ) -> Iterator[dict[str, Any]]:
        """Every page of a collection; a next link carries its own query, so params go only on the first."""
        page = self.get(url, params, prefer)
        yield page
        while next_link := page.get("@odata.nextLink"):
            page = self.get(next_link, prefer=prefer)
            yield page

    def mailboxes(self) -> Iterator[Mailbox]:
        """Enabled users that have a mail address: a user without one has no mailbox to read."""
        params = {"$select": "id,userPrincipalName,mail", "$filter": "accountEnabled eq true", "$top": "999"}
        for page in self.pages(f"{GRAPH_URL}/users", params):
            for user in page.get("value", []):
                mailbox = validated(Mailbox, user, "user")
                if mailbox.mail:
                    yield mailbox
