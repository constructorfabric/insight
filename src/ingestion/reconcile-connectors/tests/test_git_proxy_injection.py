"""Reconcile injects a git-cli-proxy token that names one tenant and one source.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "python" / "git_proxy_injection.py"

KEY = "example-signing-key"
TENANT = "0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f"
SOURCE = "main"
#: INVARIANT: the same vector is in git-cli-proxy src/api/auth.rs; the proxy must accept it.
TOKEN = (
    "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9"
    ".eyJhdWQiOiJnaXQtY2xpLXByb3h5Iiwic291cmNlX2lkIjoibWFpbiIsInRlbmFudF9pZCI6IjBmNmIzYzJlLTVkNGEtNGU3Yi05YzFkLTJhM2I0YzVkNmU3ZiJ9"
    ".FvkoegujiARqDHR3U0eeJKY43cj1RDT8Nx291qa_ovo"
)


def inject(tenant: str, source: str = SOURCE, key: str = KEY) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), tenant, source],
        env={"GIT_PROXY_URL": "https://proxy.example.com", "GIT_PROXY_TOKEN": key},
        capture_output=True,
        text=True,
        check=False,
    )


def token_for(tenant: str, source: str) -> str:
    return json.loads(inject(tenant, source).stdout)["git_proxy_token"]


def test_the_token_names_the_tenant_and_source_and_matches_the_proxy_vector() -> None:
    result = inject(TENANT)

    assert result.returncode == 0, result.stderr
    assert json.loads(result.stdout) == {"git_proxy_url": "https://proxy.example.com", "git_proxy_token": TOKEN}


def test_each_tenant_and_source_gets_its_own_token_and_the_key_never_leaves() -> None:
    other_tenant = "1a2b3c4d-0000-4000-8000-000000000001"
    tokens = {token_for(TENANT, SOURCE), token_for(other_tenant, SOURCE), token_for(TENANT, "second")}

    assert len(tokens) == 3, "a token of one tenant or source must not serve another"
    assert all(KEY not in token for token in tokens), "the signing key must not reach a connector"


@pytest.mark.parametrize(
    ("tenant", "source"),
    [
        ("", SOURCE),
        ("tenant-1", SOURCE),
        (TENANT.upper(), SOURCE),
        (f"{TENANT} ", SOURCE),
        (TENANT, ""),
        (TENANT, "   "),
    ],
)
def test_a_bad_tenant_or_an_empty_source_is_refused(tenant: str, source: str) -> None:
    result = inject(tenant, source)

    assert result.returncode == 1, f"should refuse: {tenant!r}, {source!r}"
    assert result.stdout == ""
