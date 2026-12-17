#!/usr/bin/env python3
import json
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

KNOWN_SECRET = "known"
SQL_ONLY_SECRET = "sqlonly"
UNAVAILABLE_SECRET = "unavailable"
TENANT_A = "00000000-0000-4000-8000-00000000000a"
TENANT_B = "00000000-0000-4000-8000-00000000000b"
TENANT_B_MARK = "tenantb"
MALFORMED_TENANT_MARK = "badtenant"
LOCK = threading.Lock()
HOST_B = "tenant-b.example"
CALLS = {"total": 0, "by_token": {}, "resources": {}, "scopes": {}, "hosts": {}}


def _tenant_of_host(host):
    return TENANT_B if host == HOST_B else TENANT_A


def _tenant_of(secret):
    if MALFORMED_TENANT_MARK in secret:
        return "not-a-uuid"
    return TENANT_B if TENANT_B_MARK in secret else TENANT_A


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def _send(self, status, headers, body=b""):
        self.send_response(status)
        for key, value in headers.items():
            self.send_header(key, value)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/calls":
            with LOCK:
                body = json.dumps(CALLS).encode()
            return self._send(200, {"Content-Type": "application/json"}, body)
        url = urlsplit(self.path)
        if url.path != "/internal/api-token/authz":
            return self._send(404, {})
        query = parse_qs(url.query)
        resource = query.get("resource", [""])[0]
        scope = query.get("scope", [""])[0]
        auth = self.headers.get("Authorization", "")
        token = auth[len("Bearer ") :] if auth.startswith("Bearer ") else ""
        with LOCK:
            CALLS["total"] += 1
            CALLS["by_token"][token] = CALLS["by_token"].get(token, 0) + 1
            CALLS["resources"].setdefault(token, []).append(resource)
            CALLS["scopes"].setdefault(token, []).append(scope)
            CALLS["hosts"].setdefault(token, []).append(self.headers.get("X-Gateway-Host", ""))
        secret = token.partition(".")[2]
        host = self.headers.get("X-Gateway-Host", "")
        if MALFORMED_TENANT_MARK not in secret and _tenant_of(secret) != _tenant_of_host(host):
            return self._send(401, {"Cache-Control": "no-store"})
        if secret.startswith(SQL_ONLY_SECRET) and scope != "sql:read":
            return self._send(403, {"Cache-Control": "no-store"})
        if secret.startswith((KNOWN_SECRET, SQL_ONLY_SECRET)):
            jwt = f"stub-jwt-for.{token}" + (f".{resource}" if resource else "")
            return self._send(
                200,
                {
                    "X-Gateway-Jwt": f"Bearer {jwt}",
                    "X-Gateway-Tenant": _tenant_of(secret),
                    "Cache-Control": "max-age=30",
                },
            )
        if secret.startswith(UNAVAILABLE_SECRET):
            return self._send(503, {"Cache-Control": "no-store"})
        self._send(401, {"Cache-Control": "no-store"})

    def log_message(self, *_args):
        pass


if __name__ == "__main__":
    host, _, port = (sys.argv[1] if len(sys.argv) > 1 else "0.0.0.0:9091").partition(":")
    ThreadingHTTPServer((host, int(port)), Handler).serve_forever()
