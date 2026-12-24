from __future__ import annotations

import base64
import hashlib
import json
from typing import Any

import httpx
from insight_stand import PersonaSession
from insight_stand.transport import RetryResetTransport

VERIFIER = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~"
CALLBACK = "http://127.0.0.1:3210/callback"
MCP_HEADERS = {
    "content-type": "application/json",
    "accept": "application/json, text/event-stream",
}


def _tool_call(name: str, arguments: dict[str, Any] | None) -> dict[str, Any]:
    return {
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": name, "arguments": arguments or {}},
    }


class ScoringAdmin:
    def __init__(self, origin: str, token: str) -> None:
        self.origin = origin.rstrip("/")
        self.token = token

    def attempt(self, name: str, arguments: dict[str, Any] | None = None) -> dict[str, Any]:
        """The tool result as it came, a refusal (`isError`) included."""
        response = httpx.post(
            f"{self.origin}/mcp/v3",
            headers={"authorization": f"Bearer {self.token}", **MCP_HEADERS},
            json=_tool_call(name, arguments),
            timeout=180.0,
        )
        assert response.status_code == 200, f"{name} {response.status_code} {response.text[:400]}"
        payload = response.json()
        assert "error" not in payload, payload
        return payload["result"]

    def call(self, name: str, arguments: dict[str, Any] | None = None) -> Any:
        result = self.attempt(name, arguments)
        if result.get("isError"):
            raise AssertionError(f"{name} refused: {result}")
        structured = result.get("structuredContent")
        if structured is not None:
            return structured
        content = result.get("content") or []
        if content and isinstance(content[0], dict) and "text" in content[0]:
            text = content[0]["text"]
            try:
                return json.loads(text)
            except json.JSONDecodeError:
                return text
        return result

    def role_id(self, name: str) -> str:
        roles = self.call("list_roles")["roles"]
        ids = [role["id"] for role in roles if role["name"] == name]
        assert len(ids) == 1, roles
        return ids[0]

    def open_rows(self, person_id: str) -> list[dict[str, Any]]:
        rows = self.call("list_person_roles", {"person_id": person_id})["rows"]
        return [row for row in rows if row["valid_to"] is None]

    def send_back_to_rule(self, person_id: str) -> None:
        self.call("clear_person_main_role", {"person_id": person_id})

        held = [
            row
            for row in self.open_rows(person_id)
            if row["kind"] == "main" and row["source"] == "admin"
        ]
        assert not held, held

    def drop_additional_role(self, person_id: str, role_id: str) -> None:
        held = [
            row
            for row in self.open_rows(person_id)
            if row["kind"] == "additional" and row["role_id"] == role_id
        ]
        if held:
            self.call(
                "remove_person_additional_role",
                {"person_id": person_id, "role_id": role_id},
            )

    def delete_role_if_present(self, role_id: str) -> None:
        roles = self.call("list_roles")["roles"]
        if any(role["id"] == role_id for role in roles):
            self.call("delete_role", {"role_id": role_id})


def _origin(session: PersonaSession) -> str:
    return session.client.base_url.rstrip("/")


def _cookie(session: PersonaSession) -> str:
    return session.session.headers()["Cookie"]


def _authorize(http: httpx.Client, cookie: str) -> tuple[httpx.Response, str, str]:
    metadata = http.get("/.well-known/oauth-protected-resource/mcp/v3")
    assert metadata.status_code == 200, metadata.text[:300]
    resource = metadata.json()["resource"]

    registered = http.post(
        "/auth/oauth/register",
        json={
            "client_name": "Example scoring client",
            "redirect_uris": [CALLBACK],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        },
    )
    assert registered.status_code == 201, registered.text[:300]
    client_id = registered.json()["client_id"]

    challenge = (
        base64.urlsafe_b64encode(hashlib.sha256(VERIFIER.encode()).digest()).rstrip(b"=").decode()
    )
    consent = http.get(
        "/auth/oauth/authorize",
        headers={"cookie": cookie},
        params={
            "response_type": "code",
            "client_id": client_id,
            "redirect_uri": CALLBACK,
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "state": "scoring",
            "resource": resource,
            "scope": "mcp:author",
        },
    )

    return consent, client_id, resource


def mcp_consent(session: PersonaSession) -> httpx.Response:
    with httpx.Client(
        base_url=_origin(session),
        timeout=30.0,
        follow_redirects=False,
        transport=RetryResetTransport(),
    ) as http:
        consent, _, _ = _authorize(http, _cookie(session))
        return consent


def scoring_admin(session: PersonaSession) -> ScoringAdmin:
    cookie = _cookie(session)
    with httpx.Client(
        base_url=_origin(session),
        timeout=30.0,
        follow_redirects=False,
        transport=RetryResetTransport(),
    ) as http:
        consent, client_id, resource = _authorize(http, cookie)
        assert consent.status_code == 200, consent.text[:400]

        csrf = http.get("/auth/csrf", headers={"cookie": cookie}).json()["csrf_token"]
        page = consent.text
        marker = 'name="request_id" value="'
        start = page.find(marker)
        assert start >= 0, page[:400]
        start += len(marker)
        request_id = page[start : page.find('"', start)]
        decision = http.post(
            "/auth/oauth/decision",
            headers={"cookie": cookie, "x-csrf-token": csrf},
            data={"request_id": request_id, "decision": "approve"},
        )
        assert decision.status_code == 200, decision.text[:400]

        code = httpx.URL(decision.json()["redirect_to"]).params["code"]
        token = http.post(
            "/auth/oauth/token",
            data={
                "grant_type": "authorization_code",
                "client_id": client_id,
                "code": code,
                "redirect_uri": CALLBACK,
                "code_verifier": VERIFIER,
                "resource": resource,
            },
        )
        assert token.status_code == 200, token.text[:400]
        return ScoringAdmin(_origin(session), token.json()["access_token"])
