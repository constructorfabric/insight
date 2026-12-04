"""The orphan GC removes only this tenant's sources.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

from reconcile_inputs import Source

ROOT = Path(__file__).resolve().parents[1]
FINDER = ROOT / "python" / "find_orphan_connections.py"

TENANT = "example-tenant"
NEIGHBOUR = "example-neighbour"


def run(tmp_path: Path, sources: list[Source]) -> subprocess.CompletedProcess[str]:
    known = tmp_path / "known.json"
    known.write_text(json.dumps(["jira"]), encoding="utf-8")
    listed = tmp_path / "sources.json"
    listed.write_text(json.dumps([s.payload() for s in sources]), encoding="utf-8")
    connections = tmp_path / "connections.json"
    rows = [
        {"connectionId": f"conn-{s.source_id}", "sourceId": s.source_id, "tags": [{"name": "insight"}]} for s in sources
    ]
    connections.write_text(json.dumps(rows), encoding="utf-8")
    argv = [sys.executable, str(FINDER), str(known), str(listed), str(connections), TENANT]
    return subprocess.run(argv, capture_output=True, text=True, check=False)


def orphans(tmp_path: Path, sources: list[Source]) -> list[str]:
    result = run(tmp_path, sources)
    assert result.returncode == 0, result.stderr
    return [line.split("\t")[1] for line in result.stdout.splitlines()]


def test_an_unknown_connector_of_another_tenant_is_not_an_orphan(tmp_path: Path) -> None:
    sources = [
        Source(f"retired-main-{TENANT}", "src-ours", tenant=TENANT),
        Source(f"retired-main-{NEIGHBOUR}", "src-neighbour", tenant=NEIGHBOUR),
        Source(f"jira-main-{TENANT}", "src-known", tenant=TENANT),
    ]

    assert orphans(tmp_path, sources) == ["src-ours"]


def test_an_orphan_with_no_tenant_stops_the_gc(tmp_path: Path) -> None:
    result = run(
        tmp_path, [Source(f"retired-main-{TENANT}", "src-ours", tenant=TENANT), Source("retired-legacy", "src-legacy")]
    )

    assert result.returncode != 0
    assert result.stdout == "", "the GC emitted a source to delete while one of unknown tenant exists"
    assert "src-legacy have no insight_tenant_id" in result.stderr
