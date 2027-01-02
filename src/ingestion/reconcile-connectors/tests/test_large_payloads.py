"""Config, catalog and state JSON larger than one exec argument reach Airbyte intact.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import json
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
MAX_ARG_STRLEN_BYTES = 128 * 1024
PAYLOAD_BYTES = 4 * MAX_ARG_STRLEN_BYTES
LARGE_CONFIG = {"hubspot_property_selection": "x" * PAYLOAD_BYTES}
LARGE_CATALOG = {"streams": [{"stream": {"name": "contacts", "jsonSchema": {"description": "x" * PAYLOAD_BYTES}}}]}
LARGE_STATE = {"stateType": "stream", "streamState": [{"cursor": "x" * PAYLOAD_BYTES}]}
CONNECTION = {"connectionId": "conn-1", "name": "example-conn", "syncCatalog": {"streams": []}}


def run(tmp_path: Path, body: str, payload: dict) -> subprocess.CompletedProcess[str]:
    (tmp_path / "payload.json").write_text(json.dumps(payload), encoding="utf-8")
    script = f"""
    set -uo pipefail
    export AIRBYTE_URL=http://127.0.0.1:1 AIRBYTE_TOKEN=example-token INSIGHT_NAMESPACE=example-namespace
    export CONNECTORS_DIR="{ROOT.parent / "connectors"}"
    source "{ROOT}/lib/reconcile.sh"
    ab__curl() {{
      case "$2" in
        /api/v1/connections/get) printf '%s' '{json.dumps(CONNECTION)}' ;;
        *) printf '%s' "$3" > "{tmp_path / "sent.json"}"; printf '{{}}' ;;
      esac
    }}
    payload="$(cat "{tmp_path / "payload.json"}")"
    {body}
    """
    return subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)


@pytest.mark.parametrize(
    ("call", "payload", "field"),
    [
        pytest.param(
            'ab_create_source ws-1 def-1 example "$payload"',
            LARGE_CONFIG,
            "connectionConfiguration",
            id="source-create",
        ),
        pytest.param(
            'ab_update_source src-1 "$payload" example', LARGE_CONFIG, "connectionConfiguration", id="source-update"
        ),
        pytest.param(
            'ab_create_connection ws-1 src-1 dest-1 example \'{"scheduleType":"manual"}\' \'[]\' "$payload" bronze_example',
            LARGE_CATALOG,
            "syncCatalog",
            id="connection-create",
        ),
        pytest.param(
            'ab_update_connection_sync_catalog conn-1 "$payload" catalog-1',
            LARGE_CATALOG,
            "syncCatalog",
            id="catalog-refresh",
        ),
        pytest.param('ab_create_or_update_state conn-1 "$payload"', LARGE_STATE, "connectionState", id="state-restore"),
    ],
)
def test_a_payload_larger_than_an_argument_reaches_airbyte(
    tmp_path: Path, call: str, payload: dict, field: str
) -> None:
    result = run(tmp_path, call, payload)

    assert result.returncode == 0, f"{call}: {result.stderr[-500:]}"
    sent = json.loads((tmp_path / "sent.json").read_text(encoding="utf-8"))
    assert sent[field] == payload, f"{call} should send the payload whole"


def test_connections_of_a_large_source_listing_are_matched(tmp_path: Path) -> None:
    sources = [{"sourceId": "src-1", "sourceDefinitionId": "def-1", "connectionConfiguration": LARGE_CONFIG}]
    connections = [{"connectionId": "conn-1", "sourceId": "src-1", "tags": []}]
    script = f"""
    python3 "{ROOT / "python" / "match_connections_to_definitions.py"}" \\
      <(cat "{tmp_path / "sources.json"}") <(printf '%s' '{json.dumps(connections)}') <(printf '%s' '["def-1"]')
    """
    (tmp_path / "sources.json").write_text(json.dumps(sources), encoding="utf-8")

    result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)

    assert result.returncode == 0, result.stderr[-500:]
    assert json.loads(result.stdout) == {"connectionId": "conn-1", "tags": []}


FAILED_WRITE_STUBS = """
ab_workspace_id() { printf 'ws-1'; }
ab_list_sources() { printf '%s' "$SOURCES"; }
ab_list_connections() { printf '[{"connectionId": "conn-1", "sourceId": "src-1"}]'; }
ab_get_state() { printf '{"stateType": "not_set"}'; }
ab_delete_source() { printf '{}'; }
reconcile_resolve_destination_id() { printf 'dest-1'; }
ab_resolve_tags() { printf '[]'; }
ab_create_source() { return 1; }
ab_update_source() { return 1; }
"""

CLASSIFY_FAILURES = {
    "failed": "reconcile_classify_change() { return 1; }",
    "empty": "reconcile_classify_change() { return 0; }",
    "garbage": "reconcile_classify_change() { printf 'Traceback'; }",
}


@pytest.mark.parametrize(
    ("stored", "target"),
    [
        pytest.param([], {"token": "a"}, id="create"),
        pytest.param(
            [{"name": "example", "sourceId": "src-1", "connectionConfiguration": {"token": "a"}}],
            {"token": "b"},
            id="update",
        ),
        pytest.param(
            [{"name": "example", "sourceId": "src-1", "connectionConfiguration": {"workspace": "a"}}],
            {"workspace": "b"},
            id="recreate",
        ),
    ],
)
def test_a_failed_source_write_fails_the_instance(tmp_path: Path, stored: list, target: dict) -> None:
    script = f"""
    set -uo pipefail
    export AIRBYTE_URL=http://127.0.0.1:1 INSIGHT_NAMESPACE=example-namespace TMPDIR="{tmp_path}"
    export CONNECTORS_DIR="{ROOT.parent / "connectors"}" SOURCES='{json.dumps(stored)}'
    source "{ROOT}/lib/reconcile.sh"
    {FAILED_WRITE_STUBS}
    reconcile_sources example '{json.dumps(target)}' {"a" * 64} def-1 example bronze_example
    """

    result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)

    assert result.returncode != 0, f"a failed write must not pass as a change: {result.stdout}"


@pytest.mark.parametrize("stub", CLASSIFY_FAILURES.values(), ids=CLASSIFY_FAILURES.keys())
def test_a_failed_config_diff_fails_the_instance(tmp_path: Path, stub: str) -> None:
    stored = [{"name": "example", "sourceId": "src-1", "connectionConfiguration": {"token": "a"}}]
    script = f"""
    set -uo pipefail
    export AIRBYTE_URL=http://127.0.0.1:1 INSIGHT_NAMESPACE=example-namespace
    export CONNECTORS_DIR="{ROOT.parent / "connectors"}" SOURCES='{json.dumps(stored)}'
    source "{ROOT}/lib/reconcile.sh"
    {FAILED_WRITE_STUBS}
    {stub}
    reconcile_sources example '{{"token": "b"}}' {"a" * 64} def-1 example bronze_example
    """

    result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)

    assert result.returncode != 0, f"a failed diff must not pass as noop: {result.stdout}"


@pytest.mark.parametrize("listing", ["not json", '{"sources": []}'], ids=["not json", "not a list"])
def test_an_unreadable_source_listing_creates_nothing(tmp_path: Path, listing: str) -> None:
    calls = tmp_path / "calls"
    script = f"""
    set -uo pipefail
    export AIRBYTE_URL=http://127.0.0.1:1 INSIGHT_NAMESPACE=example-namespace
    export CONNECTORS_DIR="{ROOT.parent / "connectors"}" SOURCES='{listing}'
    source "{ROOT}/lib/reconcile.sh"
    {FAILED_WRITE_STUBS}
    ab_create_source() {{ printf 'create\\n' >> "{calls}"; printf '{{"sourceId": "src-new"}}'; }}
    reconcile_sources example '{{"token": "a"}}' {"a" * 64} def-1 example bronze_example
    """

    result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)

    assert result.returncode != 0, f"should refuse: {listing}"
    assert not calls.exists(), "a source was created from an unreadable listing"


RECREATE_STUBS = """
calls() { printf '%s\\n' "$*" >> "$CALLS"; }
ab_workspace_id() { printf 'ws-1'; }
ab_list_connections() { printf '[{"connectionId": "conn-1", "sourceId": "src-1"}]'; }
ab_get_state() { printf '{"stateType": "stream"}'; }
reconcile_resolve_destination_id() { printf 'dest-1'; }
ab_resolve_tags() { printf '[]'; }
state_backup_put() { cat >/dev/null; calls backup "$1"; }
ab_delete_source() { calls delete "$1"; return "$DELETE_RC"; }
ab_create_source() { calls create; return 1; }
"""


@pytest.mark.parametrize(
    ("delete_rc", "expected"),
    [
        pytest.param(1, ["backup example", "delete src-1"], id="failed-delete-stops-before-create"),
        pytest.param(0, ["backup example", "delete src-1", "create"], id="state-is-in-the-secret-before-delete"),
    ],
)
def test_a_recreate_keeps_the_state_and_stops_at_a_failed_step(
    tmp_path: Path, delete_rc: int, expected: list[str]
) -> None:
    script = f"""
    set -uo pipefail
    export AIRBYTE_URL=http://127.0.0.1:1 INSIGHT_NAMESPACE=example-namespace CALLS="{tmp_path / "calls"}"
    export CONNECTORS_DIR="{ROOT.parent / "connectors"}" DELETE_RC={delete_rc}
    export RECONCILE_STATE_BACKUP_SECRET=example-state
    source "{ROOT}/lib/reconcile.sh"
    {RECREATE_STUBS}
    reconcile_recreate_with_state "" src-1 def-1 example '{{}}' {"a" * 64} example bronze_example
    """

    result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)

    assert result.returncode != 0, result.stdout
    assert (tmp_path / "calls").read_text(encoding="utf-8").splitlines() == expected


def test_a_failed_source_listing_creates_nothing(tmp_path: Path) -> None:
    calls = tmp_path / "calls"
    script = f"""
    set -uo pipefail
    export AIRBYTE_URL=http://127.0.0.1:1 INSIGHT_NAMESPACE=example-namespace
    export CONNECTORS_DIR="{ROOT.parent / "connectors"}"
    source "{ROOT}/lib/reconcile.sh"
    ab_workspace_id() {{ printf 'ws-1'; }}
    ab_list_sources() {{ return 1; }}
    ab_create_source() {{ printf 'create\\n' >> "{calls}"; printf '{{"sourceId": "src-2"}}'; }}
    reconcile_sources example '{{"token": "a"}}' {"a" * 64} def-1 example bronze_example
    """

    result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)

    assert result.returncode != 0, result.stdout
    assert not calls.exists(), "a failed listing must not lead to a second source"
