"""A connection name cut off mid-rename is finished by a later pass.

The connection's name is derived from its source on every pass.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import json
import subprocess
from dataclasses import dataclass
from pathlib import Path

import pytest
from reconcile_inputs import sync_user

ROOT = Path(__file__).resolve().parents[1]

TENANT = "0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f"
FORMER = "example-legacy"
SOURCE_NAME = f"jira-main-{TENANT}"
CFG_HASH = "abcdefabcdef0123"
TAGS = [{"name": "insight"}, {"name": f"cfg-hash:{CFG_HASH[:12]}"}]
DESTINATION = "dest-1"


#: Airbyte answered from files the test writes; every write is
#: recorded and applied, so a second pass sees what the first one left. A
#: name listed in FAIL fails; one listed in LOSE succeeds and then fails.
STUBS = r"""
ab_workspace_id()      { printf 'ws-1'; }
ab_list_connections()  { cat "$CONNECTIONS"; [[ -z "${LIST_FAILS:-}" ]]; }
reconcile_resolve_destination_id() { printf 'BOOTSTRAP_CONNECTION\n' >> "$CALLS"; return 1; }
ab_rename_connection() {
  printf 'RENAME_CONNECTION %s %s\n' "$1" "$2" >> "$CALLS"
  [[ " ${FAIL:-} " == *" $1 "* ]] && return 1
  python3 - "$CONNECTIONS" "$1" "$2" <<'PY'
import json, sys
path, ident, name = sys.argv[1:]
rows = json.load(open(path))
for row in rows:
    if row["connectionId"] == ident:
        row["name"] = name
json.dump(rows, open(path, "w"))
PY
  [[ " ${LOSE:-} " != *" $1 "* ]]
}
kubectl() { [[ " $* " != *" get secret "* ]] || printf '{}'; }
"""


@dataclass(frozen=True)
class Pass:
    code: int
    calls: list[str]


def run(tmp_path: Path, command: str, **env: str) -> Pass:
    calls = tmp_path / "calls"
    calls.unlink(missing_ok=True)
    exports = " ".join(f'{key}="{value}"' for key, value in env.items())
    script = f"""
    set -uo pipefail
    export INSIGHT_NAMESPACE=insight CONNECTORS_DIR="{ROOT}/../connectors" AIRBYTE_URL=http://127.0.0.1:1
    export RECONCILE_STATE_BACKUP_SECRET=insight-reconcile-state
    export CONNECTIONS="{tmp_path / "connections.json"}" CALLS="{calls}" {exports}
    source "{ROOT}/lib/reconcile.sh"
    {STUBS}
    {command}
    """
    result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)
    recorded = calls.read_text(encoding="utf-8").splitlines() if calls.exists() else []
    return Pass(result.returncode, recorded)


def connections(tmp_path: Path, name: str) -> None:
    rows = [{"connectionId": "conn-1", "sourceId": "src-1", "destinationId": DESTINATION, "name": name, "tags": TAGS}]
    (tmp_path / "connections.json").write_text(json.dumps(rows), encoding="utf-8")


def connection_name(tmp_path: Path) -> str:
    return json.loads((tmp_path / "connections.json").read_text(encoding="utf-8"))[0]["name"]


def reconcile_connection(tmp_path: Path, **env: str) -> Pass:
    command = f"""
    {sync_user(tmp_path / "sync-user", DESTINATION)}
    ab_destination_credentials_init || exit 1
    reconcile_connections jira src-1 {CFG_HASH} bronze_jira {SOURCE_NAME} '{{}}'
    """
    return run(tmp_path, command, **env)


def test_a_connection_with_another_name_is_renamed_in_place(tmp_path: Path) -> None:
    connections(tmp_path, f"jira-main-{FORMER}-conn")

    result = reconcile_connection(tmp_path)

    assert result.code == 0
    assert result.calls == [f"RENAME_CONNECTION conn-1 {SOURCE_NAME}-conn"]


def test_a_connection_already_on_the_tenant_is_left_alone(tmp_path: Path) -> None:
    connections(tmp_path, f"{SOURCE_NAME}-conn")

    assert reconcile_connection(tmp_path) == Pass(0, [])


@pytest.mark.parametrize("failure", [{"FAIL": "conn-1"}, {"LOSE": "conn-1"}], ids=["fails", "reply lost"])
def test_a_connection_rename_cut_off_is_finished_by_the_next_pass(tmp_path: Path, failure: dict[str, str]) -> None:
    connections(tmp_path, f"jira-main-{FORMER}-conn")

    first = reconcile_connection(tmp_path, **failure)
    second = reconcile_connection(tmp_path)

    assert first.code != 0, "a failed rename is reported, not logged as done"
    assert second.code == 0
    assert connection_name(tmp_path) == f"{SOURCE_NAME}-conn"


@pytest.mark.parametrize(
    ("listing", "env"),
    [("[]", {"LIST_FAILS": "1"}), ("not json", {})],
    ids=["the request fails", "the payload is unreadable"],
)
def test_an_unread_connection_listing_stops_the_pass_without_writing(
    tmp_path: Path, listing: str, env: dict[str, str]
) -> None:
    (tmp_path / "connections.json").write_text(listing, encoding="utf-8")

    result = reconcile_connection(tmp_path, **env)

    assert result.code != 0, f"should refuse: {env or listing}"
    assert result.calls == [], "nothing is created or renamed from an unread listing"
