#!/usr/bin/env python3
"""Build the git-cli-proxy fields that reconcile injects into a source config.

CLI:    git_proxy_injection.py <tenant_id> <source_id>
Env:    GIT_PROXY_URL, GIT_PROXY_TOKEN (the HMAC key of the proxy)
Stdout: {"git_proxy_url": ..., "git_proxy_token": ...} as JSON.
Exit:   0 on success, 1 when tenant_id is not a lowercase UUID or source_id is empty.

The token is an HS256 JWT that names one tenant and one source. The proxy takes
both from the token only, so a connector cannot read the cache of another
tenant or another source. The token has no time claims: the same inputs give
the same token, and the cfg-hash moves only when the key, the tenant or the
source changes.
"""

import base64
import hashlib
import hmac
import json
import os
import sys
import uuid

AUDIENCE = "git-cli-proxy"
URL_FIELD = "git_proxy_url"
TOKEN_FIELD = "git_proxy_token"
GIT_PROXY_FIELDS = frozenset({URL_FIELD, TOKEN_FIELD})


def _b64(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode("ascii")


def _compact(value: dict[str, str]) -> bytes:
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode("utf-8")


def source_token(signing_key: str, tenant_id: str, source_id: str) -> str:
    header = _b64(_compact({"alg": "HS256", "typ": "JWT"}))
    claims = _b64(_compact({"aud": AUDIENCE, "source_id": source_id, "tenant_id": tenant_id}))
    signed = f"{header}.{claims}"
    tag = hmac.new(signing_key.encode("utf-8"), signed.encode("ascii"), hashlib.sha256).digest()
    return f"{signed}.{_b64(tag)}"


def is_lowercase_uuid(value: str) -> bool:
    try:
        return str(uuid.UUID(value)) == value
    except ValueError:
        return False


def main() -> int:
    if len(sys.argv) != 3:
        sys.stderr.write("git_proxy_injection: expected 2 args (tenant_id, source_id)\n")
        return 2
    tenant_id, source_id = sys.argv[1], sys.argv[2]
    if not is_lowercase_uuid(tenant_id):
        sys.stderr.write("git_proxy_injection: tenant_id is not a lowercase UUID\n")
        return 1
    if not source_id.strip():
        sys.stderr.write("git_proxy_injection: source_id is empty\n")
        return 1

    injected = {
        URL_FIELD: os.environ["GIT_PROXY_URL"],
        TOKEN_FIELD: source_token(os.environ["GIT_PROXY_TOKEN"], tenant_id, source_id),
    }
    sys.stdout.write(json.dumps(injected))
    return 0


if __name__ == "__main__":
    sys.exit(main())
