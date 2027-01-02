"""A fake GitHub for the tenant contract guard: OAuth and the user profile.

Keycloak's `github` provider reads `<baseUrl>/login/oauth/*` and
`<apiUrl>/user`. The profile has the numeric `id` that GitHub uses as the
stable ID of an account. Runs on the standard library in a python container.
"""

import json
import sys
import urllib.parse
from http.server import BaseHTTPRequestHandler, HTTPServer

PROFILE = {"id": 583231, "login": "alice-gh", "name": "Alice Example", "email": "alice@example.com"}
TOKEN = "guard-github-token"


class FakeGitHub(BaseHTTPRequestHandler):
    def _send(self, status: int, body: dict | None = None, location: str | None = None) -> None:
        payload = json.dumps(body).encode() if body is not None else b""
        self.send_response(status)
        if location:
            self.send_header("Location", location)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_GET(self) -> None:
        url = urllib.parse.urlsplit(self.path)
        query = dict(urllib.parse.parse_qsl(url.query))
        if url.path == "/login/oauth/authorize":
            back = urllib.parse.urlencode({"code": "guard-code", "state": query.get("state", "")})
            self._send(302, location=f"{query['redirect_uri']}?{back}")
        elif url.path == "/api/user" and self.headers.get("Authorization", "").endswith(TOKEN):
            self._send(200, PROFILE)
        else:
            self._send(404, {"message": "Not Found"})

    def do_POST(self) -> None:
        if urllib.parse.urlsplit(self.path).path == "/login/oauth/access_token":
            self._send(200, {"access_token": TOKEN, "token_type": "bearer", "scope": "user:email"})
        else:
            self._send(404, {"message": "Not Found"})


if __name__ == "__main__":
    HTTPServer(("0.0.0.0", int(sys.argv[1])), FakeGitHub).serve_forever()  # noqa: S104 — container-only
