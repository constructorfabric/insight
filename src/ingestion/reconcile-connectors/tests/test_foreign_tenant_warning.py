"""A CronWorkflow of another tenant is reported, never changed.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]


def warn(listing: str, *tenants: str, get_fails: bool = False) -> subprocess.CompletedProcess[str]:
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
    argo_warn_foreign_tenant_cronworkflows {" ".join(tenants or ("example-tenant",))}
    """
    return subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)


def test_only_the_other_tenants_cronworkflows_are_named() -> None:
    result = warn("jira-main-example--sync\\texample-tenant\\njira-main-former-sync\\tformer\\nzoom-main-x-sync\\t\\n")

    assert result.returncode == 0, result.stderr
    lines = result.stdout.splitlines()
    assert [line.split()[2] for line in lines] == ["jira-main-former-sync", "zoom-main-x-sync"], lines
    assert all(line.startswith("WARN ") for line in lines)
    assert "MUTATION" not in result.stdout


def test_the_cronworkflows_of_every_tenant_with_a_secret_are_not_named() -> None:
    result = warn(
        "jira-a-sync\\texample-tenant\\njira-b-sync\\tneighbour-tenant\\njira-c-sync\\tformer\\n",
        "example-tenant",
        "neighbour-tenant",
    )

    assert result.returncode == 0, result.stderr
    assert [line.split()[2] for line in result.stdout.splitlines()] == ["jira-c-sync"]


def test_a_failed_listing_is_reported() -> None:
    result = warn("", get_fails=True)

    assert result.returncode == 0
    assert result.stdout.startswith("WARN CronWorkflow listing for the tenant check failed")


@pytest.mark.parametrize("owner", ["neighbour-tenant", ""], ids=["other-tenant", "no-tenant"])
def test_a_delete_leaves_a_cronworkflow_of_another_tenant_and_prints_nothing(owner: str) -> None:
    script = f"""
    set -euo pipefail
    export INSIGHT_NAMESPACE=insight
    source "{ROOT}/lib/argo.sh"
    log_line() {{ printf '%s\\n' "$*"; }}
    kubectl() {{
      case "$*" in
        *' get cronworkflow.argoproj.io/'*) printf '{owner}' ;;
        *) printf 'MUTATION %s\\n' "$*" ;;
      esac
    }}
    _argo_delete_cronworkflow_named example-tenant jira-main-example-sync
    _argo_delete_cronworkflow_named example-tenant jira-main-example-sync retire
    """
    result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)

    assert result.returncode == 0, result.stderr
    assert result.stdout == "", f"callers read output as a delete: {result.stdout!r}"
    assert result.stderr == ""


def test_the_warning_names_the_tenant_of_the_cronworkflow_for_that_line_only() -> None:
    script = f"""
    set -uo pipefail
    export INSIGHT_NAMESPACE=insight INSIGHT_TENANT_ID=example-tenant
    source "{ROOT}/lib/argo.sh"
    log_line() {{ printf '%s|%s\\n' "${{INSIGHT_TENANT_ID:-}}" "$*"; }}
    kubectl() {{ printf 'jira-a-sync\\tformer\\n'; }}
    argo_warn_foreign_tenant_cronworkflows example-tenant
    printf 'after=%s\\n' "$INSIGHT_TENANT_ID"
    """
    result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)

    assert result.returncode == 0, result.stderr
    assert result.stdout.splitlines() == [
        "former|WARN CronWorkflow jira-a-sync has tenant 'former', and no connector Secret names this tenant. "
        'It continues to sync. Reconcile does not change it; see README "Tenants".',
        "after=example-tenant",
    ]
