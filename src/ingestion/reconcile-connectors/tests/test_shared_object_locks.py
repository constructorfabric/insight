"""Two runs at once create one connector definition and one shared destination.

The tick and a run for one instance, or two runs for one instance each, can
reach a find-then-create step together. Each run takes the lock of the object
before it looks for it, so the second run finds what the first one created.

The lease is a fake with the protocol of `schedule_lock.py hold`: a directory
per lock key stands for `GET_LOCK`.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]

FAKE_LEASE = """
export CONNECTOR_SCHEDULES_DB_NAME=example
python3() {
  if [[ "$1" == */schedule_lock.py && "$2" == hold ]]; then
    local lock="$LOCKS/$(printf '%s' "${*:3}" | tr ' /' '__')"
    until mkdir "$lock" 2>/dev/null; do sleep 0.1; done
    printf 'HOLD %s\\n' "${*:3}" >> "$CALLS"
    printf 'held 1\\n'
    cat >/dev/null
    rmdir "$lock"
    return 0
  fi
  command python3 "$@"
}
"""

DEFINITION = """
ab_list_definitions() { cat "$STORE"; }
ab_create_custom_cdk_definition() {
  sleep 1
  printf 'CREATE\\n' >> "$CALLS"
  printf '[{"name": "alpha", "sourceDefinitionId": "def-alpha", "custom": true}]' > "$STORE"
  printf def-alpha
}
ab_get_definition() { printf '{"dockerRepository": "example.registry/source-alpha", "dockerImageTag": "1.0.0"}'; }
run() { reconcile_definitions example-workspace alpha 1.0.0 cdk "$STORE" example.registry/source-alpha:1.0.0 > "$1"; }
"""

MIGRATION = DEFINITION + """
ab_list_sources() { printf '[]'; }
ab_builder_find_by_definition() { :; }
ab_delete_source_definition() { printf '[]' > "$STORE"; sleep 1; }
run() {
  if [[ "$1" == */first ]]; then
    reconcile_migrate_definition_kind alpha def-old example.registry/source-alpha:1.0.0
    reconcile_find_custom_definition_id example-workspace alpha > "$1"
  else
    sleep 0.3
    reconcile_definitions example-workspace alpha 1.0.0 cdk "$STORE" example.registry/source-alpha:1.0.0 > "$1"
  fi
}
"""

DESTINATION = """
export RECONCILE_DEST_CLICKHOUSE_HOST=clickhouse.example.test RECONCILE_DEST_CLICKHOUSE_PORT=8123
export RECONCILE_DEST_CLICKHOUSE_DATABASE=insight RECONCILE_DEST_CLICKHOUSE_USERNAME=insight
export RECONCILE_DEST_CLICKHOUSE_PASSWORD=example-password
ab_destination_definition_by_name() { printf 'def-clickhouse\\t2.1.29\\n'; }
ab_ensure_destination() {
  if [[ -s "$STORE" ]]; then cat "$STORE"; return 0; fi
  sleep 1
  printf 'CREATE\\n' >> "$CALLS"
  printf dest-clickhouse | tee "$STORE"
}
run() { reconcile_resolve_destination_id example > "$1"; }
"""


@pytest.mark.parametrize(
    ("step", "stored"),
    [
        (DEFINITION, "[]"),
        (MIGRATION, '[{"name": "alpha", "sourceDefinitionId": "def-old", "custom": true}]'),
        (DESTINATION, ""),
    ],
    ids=["definition", "migration", "destination"],
)
def test_two_runs_at_once_create_the_shared_object_once(tmp_path: Path, step: str, stored: str) -> None:
    store = tmp_path / "store"
    store.write_text(stored, encoding="utf-8")
    (tmp_path / "locks").mkdir()
    script = f"""
    set -uo pipefail
    export INSIGHT_NAMESPACE=example CONNECTORS_DIR=/nonexistent AIRBYTE_URL=http://127.0.0.1:1
    export INSIGHT_TENANT_ID=example-tenant
    export STORE="{store}" CALLS="{tmp_path / "calls"}" LOCKS="{tmp_path / "locks"}"
    source "{ROOT}/lib/reconcile.sh"
    log_line() {{ :; }}
    reconcile__log() {{ :; }}
    ab_workspace_id() {{ printf example-workspace; }}
    {FAKE_LEASE}
    {step}
    run "{tmp_path / "first"}" &
    run "{tmp_path / "second"}" &
    wait
    """
    env = {**os.environ, "PATH": f"{Path(sys.executable).parent}{os.pathsep}{os.environ['PATH']}"}

    result = subprocess.run(["bash", "-c", script], env=env, capture_output=True, text=True, check=False)

    calls = (tmp_path / "calls").read_text(encoding="utf-8").splitlines()
    assert calls.count("CREATE") == 1, f"two runs created the object: {calls} {result.stderr}"
    used = {(tmp_path / run).read_text().split("\t")[-1].strip() for run in ("first", "second")}
    assert len(used) == 1, f"both runs use one object: {used}"
