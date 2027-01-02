#!/usr/bin/env python3
"""Minimal Identity stub for the authenticator e2e runner (dev/CI only).

Answers the authenticator's internal identity lookups (mirrors
identity-resolution's real handlers):

- `GET /internal/persons/by-external-id?source_type=...&external_id=...`
  (login bootstrap)
- `GET /internal/persons/by-email-override?email=...` (admin `__override`)
- `GET /internal/persons/active-roles?person_id=...` (live authorization)

Two test seams beyond the lookups:

- `POST /__test/roles-stall?person_id=P&seconds=N` arms a one-shot stall on
  the next active-roles call FOR THAT PERSON, so an e2e can hold Identity open
  the way a restarting one does.
- `POST /__test/roles?person_id=P&roles=a,b` sets the active roles of that
  person. A person with no set roles has `user` and `admin`.
- `POST /__test/bind?source_type=S&external_id=E&person_id=P` binds that
  external id to person P, so logins through two IdPs can resolve one person.

Both are addressed by person so a suite running its tests concurrently cannot
consume another's seam, and so a seam left armed by a failed test dies with
its own dedicated user.

Each answers with a deterministic `insight_source_id`, so the login loop and
the `__override` view-as loop can resolve a person without standing up the
real identity-resolution service + seeding. The real endpoints gate on a
service gateway JWT; the stub ignores the bearer (test seam). Any other path
404s. Bind address from argv[1] (default 127.0.0.1:8092).
"""

import hashlib
import json
import sys
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

UNKNOWN_PERSON_PREFIX = "unknown-"


def person_id_for(*parts: str) -> str:
    digest = hashlib.sha256(f"identity-stub:{':'.join(parts)}".encode()).digest()
    return str(uuid.UUID(bytes=digest[:16]))


_roles_stalls: dict[str, float] = {}
_roles: dict[str, list[str]] = {}
_bindings: dict[tuple[str, str], str] = {}
DEFAULT_ROLES = ["user", "admin"]
_stall_lock = threading.Lock()


def take_roles_stall(person_id: str) -> float:
    with _stall_lock:
        return _roles_stalls.pop(person_id, 0.0)


class Handler(BaseHTTPRequestHandler):
    BY_EXTERNAL_ID_PATH = "/internal/persons/by-external-id"
    BY_ROSTER_EMAIL_PATH = "/internal/persons/by-roster-email"
    BY_EMAIL_OVERRIDE_PATH = "/internal/persons/by-email-override"
    ACTIVE_ROLES_PATH = "/internal/persons/active-roles"
    ROLES_STALL_PATH = "/__test/roles-stall"
    ROLES_PATH = "/__test/roles"
    BIND_PATH = "/__test/bind"

    def do_POST(self):  # noqa: N802
        split = urlsplit(self.path)
        if split.path == self.BIND_PATH:
            query = parse_qs(split.query)
            source_type, external_id, person_id = (
                (query.get(k) or [""])[0] for k in ("source_type", "external_id", "person_id")
            )
            if not (source_type and external_id and person_id):
                self.send_response(400)
                self.end_headers()
                return
            with _stall_lock:
                _bindings[(source_type, external_id)] = person_id
            self.send_response(204)
            self.end_headers()
            return
        if split.path == self.ROLES_PATH:
            query = parse_qs(split.query)
            person_id = (query.get("person_id") or [""])[0]
            roles = [r for r in (query.get("roles") or [""])[0].split(",") if r]
            if not person_id:
                self.send_response(400)
                self.end_headers()
                return
            with _stall_lock:
                _roles[person_id] = roles
            self.send_response(204)
            self.end_headers()
            return
        if split.path != self.ROLES_STALL_PATH:
            self.send_response(501)
            self.end_headers()
            return
        query = parse_qs(split.query)
        person_id = (query.get("person_id") or [""])[0]
        try:
            seconds = max(0.0, float((query.get("seconds") or ["0"])[0]))
        except ValueError:
            seconds = -1.0
        if not person_id or seconds < 0:
            self.send_response(400)
            self.end_headers()
            return
        with _stall_lock:
            _roles_stalls[person_id] = seconds
        self.send_response(204)
        self.end_headers()

    def do_GET(self):  # noqa: N802
        split = urlsplit(self.path)
        query = parse_qs(split.query)

        if split.path == self.ACTIVE_ROLES_PATH:
            person_id = (query.get("person_id") or [""])[0]
            if not person_id:
                self.send_response(400)
                self.end_headers()
                return
            time.sleep(take_roles_stall(person_id))
            with _stall_lock:
                roles = _roles.get(person_id, DEFAULT_ROLES)
            body = json.dumps({"roles": roles}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return

        if split.path == self.BY_EXTERNAL_ID_PATH:
            source_type = (query.get("source_type") or [""])[0]
            external_id = (query.get("external_id") or [""])[0]
            if not source_type or not external_id:
                self.send_response(400)
                self.end_headers()
                return
            key = ("email", external_id) if "@" in external_id else ("id", source_type, external_id)
            value_type, value = "id", external_id
            with _stall_lock:
                bound = _bindings.get((source_type, external_id))
        elif split.path == self.BY_ROSTER_EMAIL_PATH:
            bound = None
            email = (query.get("email") or [""])[0]
            if not email:
                self.send_response(400)
                self.end_headers()
                return
            key = ("email", email)
            value_type, value = "email", email
        elif split.path == self.BY_EMAIL_OVERRIDE_PATH:
            bound = None
            email = (query.get("email") or [""])[0]
            if not email:
                self.send_response(400)
                self.end_headers()
                return
            key = ("email", email)
            value_type, value = "email", email
        else:
            self.send_response(404)
            self.end_headers()
            return

        if value.startswith(UNKNOWN_PERSON_PREFIX):
            self.send_response(404)
            self.end_headers()
            return

        body = json.dumps(
            {
                "value_type": value_type,
                "value": value,
                "insight_source_type": "person",
                "insight_source_id": bound or person_id_for(*key),
            }
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_args):
        pass


if __name__ == "__main__":
    host, _, port = (sys.argv[1] if len(sys.argv) > 1 else "127.0.0.1:8092").partition(":")
    ThreadingHTTPServer((host, int(port)), Handler).serve_forever()
