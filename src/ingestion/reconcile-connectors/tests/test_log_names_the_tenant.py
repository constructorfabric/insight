"""Every reconcile log line names the tenant of the run, and only that tenant.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import json
import os
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]

TENANT_A = "00000000-0000-4000-8000-00000000000a"
TENANT_B = "00000000-0000-4000-8000-00000000000b"


def run_lines(tenant: str) -> list[dict]:
    script = f"""
    set -euo pipefail
    source "{ROOT}/lib/log.sh"
    log_init
    log_line WARN "connector: one change"
    log_event reconcile.started "starting" '{{"subcommand":"run"}}'
    log_run_summary 1 0
    """
    env = {**os.environ, "INSIGHT_TENANT_ID": tenant}
    result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=True, env=env)
    return [json.loads(line) for line in result.stdout.splitlines()]


@pytest.mark.parametrize(("own", "other"), [(TENANT_A, TENANT_B), (TENANT_B, TENANT_A)])
def test_each_line_carries_the_run_tenant_and_never_another(own: str, other: str) -> None:
    run_lines(other)
    lines = run_lines(own)

    assert len(lines) == 3, lines
    assert [line["tenant_id"] for line in lines] == [own] * 3, f"should name only {own}: {lines!r}"
    assert other not in json.dumps(lines)


def test_a_run_without_a_tenant_adds_no_tenant_field() -> None:
    lines = run_lines("")

    assert all("tenant_id" not in line for line in lines), lines
