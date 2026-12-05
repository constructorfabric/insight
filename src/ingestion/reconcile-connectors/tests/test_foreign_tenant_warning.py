"""A CronWorkflow of another tenant is reported, never changed.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def warn(listing: str, *, get_fails: bool = False) -> subprocess.CompletedProcess[str]:
    script = f"""
    set -uo pipefail
    export INSIGHT_NAMESPACE=insight
    source "{ROOT}/lib/argo.sh"
    log_line() {{ printf '%s\\n' "$*"; }}
    kubectl() {{
      case "$*" in
        *' get '*) {"echo 'connection refused'; return 1" if get_fails else f"printf '{listing}'"} ;;
        *) printf 'MUTATION %s\\n' "$*" ;;
      esac
    }}
    argo_warn_foreign_tenant_cronworkflows example-tenant
    """
    return subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)


def test_only_the_other_tenants_cronworkflows_are_named() -> None:
    result = warn("jira-main-example--sync\\texample-tenant\\njira-main-former-sync\\tformer\\nzoom-main-x-sync\\t\\n")

    assert result.returncode == 0, result.stderr
    lines = result.stdout.splitlines()
    assert [line.split()[2] for line in lines] == ["jira-main-former-sync", "zoom-main-x-sync"], lines
    assert all(line.startswith("WARN ") for line in lines)
    assert "MUTATION" not in result.stdout


def test_a_failed_listing_is_reported() -> None:
    result = warn("", get_fails=True)

    assert result.returncode == 0
    assert result.stdout.startswith("WARN CronWorkflow listing for the tenant check failed")
