"""Two runs at once create one connector definition and one shared destination.

The tick and a run for one instance, or two runs for one instance each, can
reach a find-then-create step together. Each run takes the lock of the object
before it looks for it, so the second run finds what the first one created.

The lease is a fake with the protocol of `schedule_lock.py hold`: a file per
lock key, created with O_EXCL through a noclobber redirection, stands for
`GET_LOCK`. Do not use `mkdir` for it. The uutils `mkdir` of Ubuntu 26.04 can
exit 0 for two processes that create one directory at the same time.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

import pytest
from reconcile_inputs import sync_user

ROOT = Path(__file__).resolve().parents[1]

FAKE_LEASE = """
export CONNECTOR_SCHEDULES_DB_NAME=example
python3() {
  if [[ "$1" == */schedule_lock.py && "$2" == hold ]]; then
    local lock="$LOCKS/$(printf '%s' "${*:3}" | tr ' /' '__')"
    until (set -o noclobber; : >"$lock") 2>/dev/null; do sleep 0.1; done
    printf 'HOLD %s\\n' "${*:3}" >> "$CALLS"
    printf 'held 1\\n'
    cat >/dev/null
    rm "$lock"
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

MIGRATION = (
    DEFINITION
    + """
ab_list_sources() { printf '[]'; }
ab_builder_find_by_definition() { :; }
ab_delete_source_definition() { printf '[]' > "$STORE"; sleep 1; }
run() {
  if [[ "$1" == */first ]]; then
    reconcile_migrate_definition_kind alpha def-old example.registry/source-alpha:1.0.0
    reconcile_find_custom_definition_id example-workspace alpha > "$1"
  else
    for _ in {1..200}; do [[ "$(<"$STORE")" == "[]" ]] && break; sleep 0.05; done
    reconcile_definitions example-workspace alpha 1.0.0 cdk "$STORE" example.registry/source-alpha:1.0.0 > "$1"
  fi
}
"""
)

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


BUSY_LEASE = """
export CONNECTOR_SCHEDULES_DB_NAME=example
python3() {
  if [[ "$1" == */schedule_lock.py && "$2" == hold ]]; then
    printf 'busy\\n'
    return 3
  fi
  command python3 "$@"
}
"""


def test_a_busy_destination_lock_gives_no_result_and_the_next_tick_retries(tmp_path: Path) -> None:
    script = f"""
    set -uo pipefail
    export INSIGHT_NAMESPACE=example CONNECTORS_DIR=/nonexistent AIRBYTE_URL=http://127.0.0.1:1
    export INSIGHT_TENANT_ID=example-tenant
    source "{ROOT}/lib/reconcile.sh"
    log_line() {{ :; }}
    ab_workspace_id() {{ printf example-workspace; }}
    ab_list_connections() {{ printf '[]'; }}
    {DESTINATION}
    {BUSY_LEASE}
    rc=0
    reconcile_connections example-connector source-1 abcdefabcdef1234 bronze_example example-source '{{}}' || rc=$?
    printf 'rc=%s\\n' "$rc"
    """
    env = {
        **os.environ,
        "PATH": f"{Path(sys.executable).parent}{os.pathsep}{os.environ['PATH']}",
        "STORE": "",
        "CALLS": str(tmp_path / "calls"),
    }

    result = subprocess.run(["bash", "-c", script], env=env, capture_output=True, text=True, check=False)

    assert result.stdout.splitlines()[-1] == "rc=3", result.stdout + result.stderr
    assert not (tmp_path / "calls").exists(), "no run creates the destination without its lock"


def test_each_call_under_the_destination_lock_has_a_time_limit(tmp_path: Path) -> None:
    (tmp_path / "bin").mkdir()
    (tmp_path / "bin" / "curl").write_text(
        """#!/usr/bin/env bash
args="$*"
printf '%s\\n' "${args//$'\\n'/ }" >> "$STATE/curl"
cat >/dev/null
case "${!#}" in
  */workspaces/list_by_organization_id) printf '{"workspaces": [{"workspaceId": "example-workspace"}]}' ;;
  */destinations/list) printf '{"destinations": []}' ;;
  */destinations/create) printf '{"destinationId": "dest-1"}\\n200' ;;
esac
"""
    )
    (tmp_path / "bin" / "curl").chmod(0o755)
    script = f"""
    export INSIGHT_NAMESPACE=example CONNECTORS_DIR=/nonexistent AIRBYTE_URL=http://airbyte.example
    source "{ROOT}/lib/reconcile.sh"
    {sync_user(tmp_path / "sync-user")}
    ab__token_for_request() {{ printf example-bearer; }}
    ab_destination_credentials_init || exit 1
    timeout() {{ TEST_TIMEOUT_SECS="$1" command timeout "$@"; }}
    ab_ensure_destination clickhouse-bronze def-clickhouse '{{"host": "clickhouse.example.test"}}'
    """
    env = {
        **os.environ,
        "PATH": f"{tmp_path / 'bin'}{os.pathsep}{Path(sys.executable).parent}{os.pathsep}{os.environ['PATH']}",
        "STATE": str(tmp_path),
    }

    result = subprocess.run(["bash", "-c", script], env=env, capture_output=True, text=True, check=False)

    assert result.stdout == "dest-1", result.stderr
    calls = (tmp_path / "curl").read_text().splitlines()
    assert len(calls) == 3, calls
    assert all("--max-time 60" in call for call in calls), calls
    log = (tmp_path / "sync-user" / "kubectl.jsonl").read_text().splitlines()
    patches = [call for call in map(json.loads, log) if "patch" in call["argv"]]
    assert len(patches) == 1, patches
    assert patches[0]["timeout"] == "60"
    argv = patches[0]["argv"]
    assert argv[:5] == ["-n", "example", "patch", "configmap", "example-destination-state"]
    assert not any(arg.startswith("--request-timeout") for arg in argv), argv


def test_a_timed_out_destination_patch_reports_failure_and_leaves_the_write_incomplete(tmp_path: Path) -> None:
    kubectl = tmp_path / "kubectl"
    kubectl.write_text("#!/usr/bin/env bash\nexec sleep 5\n")
    kubectl.chmod(0o755)
    script = f"""
    source "{ROOT}/lib/destination-credentials.sh"
    AB_DESTINATION_CALL_TIMEOUT_SECS=1
    INSIGHT_NAMESPACE=example
    RECONCILE_DESTINATION_STATE=example-destination-state
    _AB_DESTINATION_REVISION=example-revision
    _AB_DESTINATION_WRITES="{tmp_path}"
    ab__destination_write() {{ :; }}
    ab_destination_update_once dest-1 '{{}}' true
    """
    result = subprocess.run(
        ["bash", "-c", script],
        env={**os.environ, "PATH": f"{tmp_path}{os.pathsep}{os.environ['PATH']}"},
        capture_output=True,
        text=True,
        timeout=4,
        check=False,
    )

    assert result.returncode == 1
    assert result.stderr == "Airbyte destination state write failed. destination=dest-1\n"
    assert (tmp_path / "dest-1").read_text() == ""
