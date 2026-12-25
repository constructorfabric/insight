from __future__ import annotations

import json
import os
import shlex
import subprocess
import sys
from pathlib import Path

import pytest
from reconcile_inputs import PROVISION_ONLY

ROOT = Path(__file__).resolve().parents[1]
REASON = "example renderer refused the schedule"

STUBS = (
    """
reconcile_resolve_deployment_schedule() { printf 'default\n0 0 * * *'; }
disc_instances_of() { printf 'main\texample-secret\thash\n'; }
valsec_check_secret() { return 0; }
reconcile_definitions() { printf 'noop\tnone\texample-definition\n'; }
ab_source_definition_spec() { printf '{}'; }
reconcile_sources() { printf 'noop\texample-source\n'; }
reconcile_connections() { printf 'noop\texample-connection\tcatalog:example\n'; }
reconcile_catalog_tag() { printf 'catalog:example'; }
reconcile_compute_connection_name() { printf 'example-connection'; }
reconcile_compute_tenant() { printf 'example-tenant'; }
reconcile_resolve_schedule() { printf 'default\n0 0 * * *'; }
adopt_match_definition() { return 0; }
adopt_tag_connection() { return 0; }
argo_render_cronworkflow() {
  printf '  example renderer refused the schedule\n\twith example detail\r\n  ' >&2
  return 1
}
kubectl() {
  if [[ "$*" == 'apply -f -' ]]; then
    printf 'unexpected apply\n' >&2
    return 1
  fi
  [[ "$*" != *' get cronworkflow.argoproj.io/'* ]] || return 0
  printf '{"metadata": {"resourceVersion": "1"}, "data": {}}'
}
"""
    + PROVISION_ONLY
)


def run_caller(caller: str, tmp_path: Path, overrides: str = "") -> subprocess.CompletedProcess[str]:
    (tmp_path / "descriptor.yaml").write_text("name: example-connector\n")
    definitions = json.dumps(
        [{"name": "example-connector", "sourceDefinitionId": "example-definition", "custom": True}]
    )
    sources = json.dumps([{"sourceId": "example-source", "sourceDefinitionId": "example-definition"}])
    connections = json.dumps([{"connectionId": "example-connection", "sourceId": "example-source", "tags": []}])
    calls = {
        "reconcile": f"""
          _reconcile_one_connector example-connector {shlex.quote(str(tmp_path))} 1 nocode '' '' \\
            bronze_example main example-secret 0 1 '' '' example-workspace
        """,
        "adopt": f"""
          _adopt_one_connector example-connector {shlex.quote(str(tmp_path))} 1 nocode '' '' \\
            0 '' example-workspace {shlex.quote(definitions)} {shlex.quote(sources)} {shlex.quote(connections)}
        """,
    }
    script = f"""
    set -uo pipefail
    export INSIGHT_NAMESPACE=example-namespace CONNECTORS_DIR={shlex.quote(str(tmp_path))}
    export AIRBYTE_URL=http://127.0.0.1:1 INSIGHT_TENANT_ID=example-tenant
    source "{ROOT}/lib/reconcile.sh"
    {STUBS}
    {overrides}
    {calls[caller]}
    """
    return subprocess.run(
        ["bash", "-c", script],
        env={
            **{key: value for key, value in os.environ.items() if not key.startswith("CONNECTOR_SCHEDULES_DB_")},
            "PATH": f"{Path(sys.executable).parent}{os.pathsep}{os.environ['PATH']}",
        },
        capture_output=True,
        text=True,
        check=False,
    )


@pytest.mark.parametrize("caller", ["reconcile", "adopt"])
def test_renderer_refusal_reaches_the_error_log(caller: str, tmp_path: Path) -> None:
    result = run_caller(caller, tmp_path)

    assert result.returncode == 1, result.stdout + result.stderr
    logs = [json.loads(line) for line in result.stdout.splitlines()]
    errors = [entry["msg"] for entry in logs if entry["level"] == "error"]
    assert len(errors) == 1, result.stdout + result.stderr
    assert errors[0] == (f"example-connector: failed to create/update Argo CronWorkflow: {REASON} with example detail")
    assert result.stderr == ""


@pytest.mark.parametrize("caller", ["reconcile", "adopt"])
@pytest.mark.parametrize("apply_rc", [0, 1, 2])
def test_apply_status_keeps_its_meaning_and_stdout_is_discarded(caller: str, apply_rc: int, tmp_path: Path) -> None:
    overrides = f"""
    argo_apply_cronworkflow() {{
      printf 'example apply stdout that is not JSON\n'
      printf '  example apply reason\n  ' >&2
      return {apply_rc}
    }}
    """
    result = run_caller(caller, tmp_path, overrides)

    assert result.returncode == (0 if apply_rc == 0 else 1), result.stdout + result.stderr
    logs = [json.loads(line) for line in result.stdout.splitlines()]
    errors = [entry["msg"] for entry in logs if entry["level"] == "error"]
    assert len(errors) == (0 if apply_rc == 0 else 1), result.stdout + result.stderr
    assert result.stderr == ""
    if apply_rc == 0:
        return

    assert errors[0].endswith(": example apply reason")
    if apply_rc == 1:
        assert "failed to create/update Argo CronWorkflow" in errors[0]
    else:
        assert "failed to remove legacy CronWorkflow" in errors[0]


@pytest.mark.parametrize("caller", ["reconcile", "adopt"])
def test_successful_apply_logs_a_release_failure_without_failing(caller: str, tmp_path: Path) -> None:
    helper = tmp_path / "apply_connector_schedule.py"
    helper.write_text(
        "import sys\n"
        "sys.stdin.read()\n"
        "print('example apply stdout that is not JSON')\n"
        "print('schedule lock release failed: ScheduleReadError', file=sys.stderr)\n"
    )
    (tmp_path / "connector_suspension.py").write_text("")
    overrides = f"""
    export CONNECTOR_SCHEDULES_DB_NAME=example
    ARGO_PY_DIR={shlex.quote(str(tmp_path))}
    argo_render_cronworkflow() {{ printf 'example rendered workflow'; }}
    _argo_delete_cronworkflow_named() {{ return 0; }}
    _argo_cronworkflow_tenant() {{ :; }}
    """
    result = run_caller(caller, tmp_path, overrides)
    assert result.returncode == 0, result.stdout + result.stderr
    logs = [json.loads(line) for line in result.stdout.splitlines()]
    warnings = [entry["msg"] for entry in logs if entry["level"] == "warn"]
    assert warnings == ["example-connector: schedule lock release failed: ScheduleReadError"]
    assert not any(entry["level"] == "error" for entry in logs)
    assert result.stderr == ""


@pytest.mark.parametrize(
    ("action", "expected_options", "manifest"),
    [
        (
            "argo_submit_sync_trigger example-connector example-connection example-tenant main example-model",
            ["--create", "--connector", "example-connector", "--source-id", "main"],
            "kind: Workflow",
        ),
        (
            "argo_apply_cronworkflow example-connector example-connection '0 0 * * *' example-tenant "
            "main example-model default $'default\\n0 0 * * *' 11111111-1111-1111-1111-111111111111",
            [
                "--connector",
                "example-connector",
                "--source-id",
                "main",
                "--connection-id",
                "11111111-1111-1111-1111-111111111111",
            ],
            "kind: CronWorkflow",
        ),
    ],
    ids=["one-shot-create", "managed-connection"],
)
def test_argo_passes_the_manifest_and_options_to_the_schedule_helper(
    action: str, expected_options: list[str], manifest: str
) -> None:
    script = f"""
    set -euo pipefail
    export INSIGHT_NAMESPACE=example-namespace CONNECTOR_SCHEDULES_DB_NAME=example
    source "{ROOT}/lib/argo.sh"
    python3() {{
      if [[ "$1" == "${{ARGO_PY_DIR}}/apply_connector_schedule.py" ]]; then
        shift
        printf '%s\\n' "$@"
        printf '\\n'
        cat
      else
        command python3 "$@"
      fi
    }}
    _argo_delete_cronworkflow_named() {{ return 0; }}
    _argo_cronworkflow_tenant() {{ :; }}
    argo_waiting_sync_trigger() {{ :; }}
    {action}
    """
    result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)

    assert result.returncode == 0, result.stderr
    options, _, rendered = result.stdout.partition("\n\n")
    assert options.splitlines() == expected_options
    assert manifest in rendered.splitlines()
