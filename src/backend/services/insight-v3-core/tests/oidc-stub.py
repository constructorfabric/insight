#!/usr/bin/env python3
"""A gateway JWT issuer for the live tests: OIDC discovery and JWKS over HTTPS.

The service verifies the gateway JWT through cf-gears-oidc-authn-plugin, which
reads discovery over HTTPS only. This stub serves both documents for one EC
P-256 key and mints ES256 tokens with that key. It uses openssl and the
standard library only, so it runs on a bare CI runner.

    oidc-stub.py serve <dir> <port>    serve discovery + JWKS from <dir>
    oidc-stub.py mint <dir> <port> <sub> <tenant> <sub_type> [<scopes>]
                                       print a signed gateway JWT
"""

from __future__ import annotations

import base64
import json
import ssl
import subprocess
import sys
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

AUDIENCE = "internal-services"
KID = "live-test"
TOKEN_TTL_SECONDS = 600


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def issuer(port: int) -> str:
    return f"https://127.0.0.1:{port}"


def public_point(directory: Path) -> bytes:
    der = subprocess.run(
        ["openssl", "ec", "-in", str(directory / "signing.pem"), "-pubout", "-outform", "DER"],
        capture_output=True,
        check=True,
    ).stdout
    return der[-64:]


def jwks(directory: Path) -> dict[str, object]:
    point = public_point(directory)
    return {
        "keys": [
            {
                "kty": "EC",
                "crv": "P-256",
                "x": b64url(point[:32]),
                "y": b64url(point[32:]),
                "use": "sig",
                "alg": "ES256",
                "kid": KID,
            }
        ]
    }


def der_integer(data: bytes, at: int) -> tuple[int, int]:
    assert data[at] == 0x02, "a DER INTEGER"
    length = data[at + 1]
    start = at + 2
    return int.from_bytes(data[start : start + length], "big"), start + length


def raw_signature(der: bytes) -> bytes:
    assert der[0] == 0x30, "a DER SEQUENCE"
    at = 3 if der[1] & 0x80 else 2
    r, at = der_integer(der, at)
    s, _ = der_integer(der, at)
    return r.to_bytes(32, "big") + s.to_bytes(32, "big")


def mint(directory: Path, port: int, claims: dict[str, object]) -> str:
    header = {"alg": "ES256", "typ": "JWT", "kid": KID}
    signing_input = f"{b64url(json.dumps(header).encode())}.{b64url(json.dumps(claims).encode())}"
    der = subprocess.run(
        ["openssl", "dgst", "-sha256", "-sign", str(directory / "signing.pem")],
        input=signing_input.encode(),
        capture_output=True,
        check=True,
    ).stdout
    return f"{signing_input}.{b64url(raw_signature(der))}"


def serve(directory: Path, port: int) -> None:
    discovery = json.dumps({"issuer": issuer(port), "jwks_uri": f"{issuer(port)}/.well-known/jwks.json"}).encode()
    keys = json.dumps(jwks(directory)).encode()
    documents = {"/.well-known/openid-configuration": discovery, "/.well-known/jwks.json": keys}

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802 - the base class names it
            body = documents.get(self.path.split("?")[0])
            if body is None:
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("content-type", "application/json")
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_args: object) -> None:
            """Quiet: the test's own output is the record."""

    server = HTTPServer(("127.0.0.1", port), Handler)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(str(directory / "tls.crt"), str(directory / "tls.key"))
    server.socket = context.wrap_socket(server.socket, server_side=True)
    server.serve_forever()


def main(argv: list[str]) -> None:
    command, directory, port = argv[1], Path(argv[2]), int(argv[3])
    if command == "serve":
        serve(directory, port)
        return

    sub, tenant, sub_type = argv[4], argv[5], argv[6]
    scopes = argv[7] if len(argv) > 7 else "user"
    now = int(time.time())
    claims: dict[str, object] = {
        "sub": sub,
        "tenant_id": tenant,
        "sub_type": sub_type,
        "roles": scopes,
        "iss": issuer(port),
        "aud": AUDIENCE,
        "iat": now,
        "exp": now + TOKEN_TTL_SECONDS,
        "jti": f"live-{now}",
    }
    print(mint(directory, port, claims))  # noqa: T201 - the shell reads the token from stdout


if __name__ == "__main__":
    main(sys.argv)
