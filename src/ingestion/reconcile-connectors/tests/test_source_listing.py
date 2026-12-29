import json
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
RECONCILE = "reconcile_sources example '{}' hash definition example-21 bronze_example"
SCRIPT = """
set -euo pipefail
export INSIGHT_NAMESPACE=example CONNECTORS_DIR=../connectors AIRBYTE_URL=http://127.0.0.1:1
source lib/reconcile.sh
ab_workspace_id() { printf workspace; }
ab__curl() {
  [[ "$1 $2" == "POST /api/v1/sources/list" ]] || return 1
  jq -cer --argjson request "$3" '
    select($request.workspaceId == "workspace")
    | .[$request.cursor // "first"] // empty
  ' "$fixture"
}
ab_create_source() { echo "unexpected create" >&2; return 1; }
reconcile__log() { echo "$*" >&2; }
fixture=$1
"""


def source(index: int) -> dict:
    return {"name": f"example-{index}", "sourceId": f"src-{index}", "connectionConfiguration": {}}


def listing(size: int) -> dict:
    pages = {}
    for start in range(0, max(size, 1), 20):
        cursor = f"src-{start}" if start else "first"
        pages[cursor] = {
            "num_connections": size,
            "sources": [source(i) for i in range(start + 1, min(start + 20, size) + 1)],
        }
    return pages


def run_listing(tmp_path: Path, pages: dict, command: str) -> subprocess.CompletedProcess[str]:
    fixture = tmp_path / "pages.json"
    fixture.write_text(json.dumps(pages))
    return subprocess.run(
        ["bash", "-c", SCRIPT + command, "bash", str(fixture)],
        cwd=ROOT,
        capture_output=True,
        text=True,
        timeout=10,
        check=False,
    )


@pytest.mark.parametrize("size", [0, 20, 21, 40, 41])
def test_lists_each_source_once_in_order(tmp_path: Path, size: int) -> None:
    result = run_listing(tmp_path, listing(size), "ab_list_sources workspace")
    assert result.returncode == 0, result.stderr
    assert json.loads(result.stdout) == [source(i) for i in range(1, size + 1)]


def test_repeated_reconciliation_reuses_the_last_source(tmp_path: Path) -> None:
    result = run_listing(tmp_path, listing(21), f"{RECONCILE}\n{RECONCILE}")
    assert result.returncode == 0, result.stderr
    assert result.stdout.splitlines() == ["noop\tsrc-21"] * 2


@pytest.mark.parametrize("cursor", ["first", "src-20"])
@pytest.mark.parametrize(
    "bad_page",
    [
        pytest.param(None, id="failed-request"),
        pytest.param({"num_connections": 21}, id="missing-sources"),
        pytest.param({"num_connections": 21, "sources": []}, id="empty-page"),
        pytest.param({"sources": [source(21)]}, id="missing-total"),
        pytest.param({"num_connections": 0, "sources": [source(21)]}, id="too-many-sources"),
        pytest.param({"num_connections": 21, "sources": [{"sourceId": "src-21"}]}, id="missing-name"),
        pytest.param({"num_connections": 21, "sources": [{"name": "example-21"}]}, id="missing-id"),
        pytest.param({"num_connections": 21, "sources": [source(21) | {"name": None}]}, id="null-name"),
    ],
)
def test_incomplete_listing_never_reaches_a_create(tmp_path: Path, cursor: str, bad_page: dict | None) -> None:
    pages = listing(21)
    pages[cursor] = bad_page
    result = run_listing(tmp_path, pages, RECONCILE)
    assert result.returncode != 0
    assert "Source listing failed" in result.stderr
    assert "unexpected create" not in result.stderr


@pytest.mark.parametrize("total, last", [(20, 21), (22, 21), (21, 1)])
def test_inconsistent_pages_return_no_partial_results(tmp_path: Path, total: int, last: int) -> None:
    pages = listing(21)
    pages["src-20"] = {"num_connections": total, "sources": [source(last)]}
    result = run_listing(tmp_path, pages, "ab_list_sources workspace")
    assert result.returncode != 0
    assert result.stdout == ""
