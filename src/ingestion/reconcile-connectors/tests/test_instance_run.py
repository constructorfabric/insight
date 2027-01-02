from __future__ import annotations

import base64
import hashlib
import json
import os
import re
import shlex
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest
from reconcile_inputs import sync_user

ROOT = Path(__file__).resolve().parents[1]
TENANT = "11111111-1111-4111-8111-111111111111"
EMPTY_DATA_CFG_HASH = hashlib.sha256(b"{}").hexdigest()
SOURCE = f"example-connector-main-{TENANT}"
FORGET = "FORGET example-connector main"

HARNESS = r"""
set -uo pipefail
calls() { printf '%s\n' "$*" >> "$CALLS"; }
log_line() { :; }
valsec_check_secret() { :; }
reconcile_definitions() { printf 'noop\tnone\texample-definition\n'; }
reconcile_instance_settings() { printf '{}'; }
reconcile_resolve_deployment_schedule() { printf 'default\n0 0 * * *'; }
reconcile_resolve_schedule() { printf 'default\n0 0 * * *'; }
reconcile_catalog_tag() { printf 'catalog:example'; }
argo_cutover_generation() { :; }
connector_schedules_writable() { :; }
ab_workspace_id() { printf 'example-workspace'; }
ab_list_sources() { cat "$STATE/sources.json"; }
ab_list_connections() { cat "$STATE/connections.json"; }
ab_source_definition_spec() { cat "$STATE/spec.json"; }
ab_check_source() { calls "CHECK"; cat "$STATE/verdict"; }
reconcile_sources() { calls "SOURCE"; printf 'noop\texample-source\n'; }
reconcile_connections() { calls "CONNECTION"; printf 'noop\texample-connection\tcatalog:example\n'; }
argo_apply_cronworkflow() {
  calls "APPLY"
  [[ -f "$STATE/cronworkflow" ]] || printf '' > "$STATE/cronworkflow"
  return "$(cat "$STATE/apply_rc" 2>/dev/null || printf 0)"
}
argo_submit_sync_trigger() { calls "TRIGGER"; }
argo_suspend_unapplied_settings() { calls "SUSPEND"; return "$(cat "$STATE/suspend_rc" 2>/dev/null || printf 0)"; }
argo_lift_unapplied_settings() { calls "LIFT"; return "$(cat "$STATE/lift_rc" 2>/dev/null || printf 0)"; }
reconcile_lock_instance() { calls "LOCK"; return "$(cat "$STATE/lock_rc" 2>/dev/null || printf 0)"; }
reconcile_unlock_instance() { calls "UNLOCK"; }
removals_forget() { calls "FORGET $1 $2"; return "$(cat "$STATE/forget_rc" 2>/dev/null || printf 0)"; }
removals_rebuild() { :; }
sweep_record_result() { local reason; reason="$(cat)"; calls "RESULT $3 $4${reason:+ $reason}"; }
kubectl() {
  case "$*" in
    *' get secret '*)
      local revision
      revision="$(head -1 "$STATE/revisions")"
      [[ "$(wc -l < "$STATE/revisions")" -lt 2 ]] || sed -i.bak 1d "$STATE/revisions"
      [[ -z "$revision" ]] || printf '{"metadata": {"resourceVersion": "%s"}, "data": %s}' "$revision" "$(cat "$STATE/data.json")" ;;
    *' get cronworkflow.argoproj.io/'*)
      [[ -f "$STATE/cronworkflow" ]] || return 0
      printf '{"metadata": {"labels": {"insight.cyberfabric.com/tenant": "%s", "insight.cyberfabric.com/secret-revision": "%s"}}}' \
        "$INSIGHT_TENANT_ID" "$(cat "$STATE/cronworkflow")" ;;
    *' label '*managed-by*) ;;
    *' label '*)
      calls "LABEL ${*: -1}"
      case "${*: -1}" in
        *-) printf '' > "$STATE/cronworkflow" ;;
        *) printf '%s' "${*: -1}" | cut -d= -f2 > "$STATE/cronworkflow" ;;
      esac ;;
    *) printf 'unexpected kubectl %s\n' "$*" >&2; return 1 ;;
  esac
}
"""


class Run:
    def __init__(self, tmp_path: Path) -> None:
        self.state = tmp_path / "state"
        self.state.mkdir()
        self.calls = tmp_path / "calls"
        self.calls.write_text("")
        (tmp_path / "descriptor.yaml").write_text("name: example-connector\n")
        self.root = tmp_path
        self.revisions("4711")
        self.verdict("passed")
        self.airbyte(source=False)
        self.data({})
        self.spec({})

    def data(self, values: dict[str, str]) -> None:
        encoded = {key: base64.b64encode(value.encode()).decode() for key, value in values.items()}
        (self.state / "data.json").write_text(json.dumps(encoded))

    def spec(self, properties: dict[str, Any]) -> None:
        (self.state / "spec.json").write_text(json.dumps({"connectionSpecification": {"properties": properties}}))

    def revisions(self, *values: str) -> None:
        (self.state / "revisions").write_text("".join(f"{value}\n" for value in values))

    def verdict(self, line: str) -> None:
        (self.state / "verdict").write_text(line + "\n")

    def airbyte(self, *, source: bool, cfg_hash: str = EMPTY_DATA_CFG_HASH) -> None:
        sources = [{"name": SOURCE, "sourceId": "example-source"}] if source else []
        connections = (
            [{"connectionId": "c", "sourceId": "example-source", "tags": ["insight", f"cfg-hash:{cfg_hash[:12]}"]}]
            if source
            else []
        )
        (self.state / "sources.json").write_text(json.dumps(sources))
        (self.state / "connections.json").write_text(json.dumps(connections))

    def cronworkflow(self, revision: str) -> None:
        (self.state / "cronworkflow").write_text(revision)

    def fail(self, name: str, rc: int) -> None:
        (self.state / name).write_text(str(rc))

    def __call__(
        self,
        source_id: str = "main",
        dry_run: bool = False,
        stubs: str = "",
        secret: str = "example-secret",
        trigger: bool = False,
    ) -> tuple[int, list[str]]:
        return self.script(
            f"""
        {"export RECONCILE_DRY_RUN=1" if dry_run else ""}
        {stubs}
        _reconcile_one_connector example-connector {shlex.quote(str(self.root))} 1 nocode '' '' \\
          bronze_example main {shlex.quote(secret)} 0 {0 if trigger else 1} example-connector {shlex.quote(source_id)} \\
          example-workspace
        """
        )

    def script(self, body: str) -> tuple[int, list[str]]:
        script = f"""
        export INSIGHT_NAMESPACE=example CONNECTORS_DIR={shlex.quote(str(self.root))}
        export AIRBYTE_URL=http://127.0.0.1:1 INSIGHT_TENANT_ID={TENANT}
        source "{ROOT}/lib/reconcile.sh"
        {HARNESS}
        {body}
        """
        result = subprocess.run(
            ["bash", "-c", script],
            env={
                **{key: value for key, value in os.environ.items() if not key.startswith("CONNECTOR_SCHEDULES_DB_")},
                "PATH": f"{Path(sys.executable).parent}{os.pathsep}{os.environ['PATH']}",
                "CALLS": str(self.calls),
                "STATE": str(self.state),
            },
            capture_output=True,
            text=True,
            check=False,
        )
        assert "unexpected kubectl" not in result.stderr, result.stderr
        return result.returncode, self.calls.read_text().splitlines()


@pytest.fixture
def run(tmp_path: Path) -> Run:
    return Run(tmp_path)


def test_a_new_instance_is_checked_then_provisioned_and_recorded_for_its_revision(run: Run) -> None:
    code, calls = run()

    assert code == 0
    assert calls == [
        "CHECK",
        "LOCK",
        "LIFT",
        "SOURCE",
        FORGET,
        "CONNECTION",
        "APPLY",
        "RESULT 4711 configured",
        "LABEL insight.cyberfabric.com/secret-revision=4711",
        "UNLOCK",
    ]


@pytest.mark.parametrize("source_step", ["return 1", "printf 'create\\t\\n'"], ids=["create-failed", "no-source-id"])
def test_an_instance_without_a_source_keeps_its_removal_record(run: Run, source_step: str) -> None:
    _, calls = run(stubs=f'reconcile_sources() {{ calls "SOURCE"; {source_step}; }}')

    assert "SOURCE" in calls
    assert FORGET not in calls


def test_a_dry_run_keeps_the_removal_record(run: Run) -> None:
    code, calls = run(dry_run=True)

    assert code == 0
    assert "SOURCE" in calls
    assert FORGET not in calls


def test_a_removal_record_that_stays_is_a_failure_of_the_tick_and_does_not_stop_the_instance(run: Run) -> None:
    run.fail("forget_rc", 1)

    _, calls = run.script(
        f"""
        _reconcile_one_connector example-connector {shlex.quote(str(run.root))} 1 nocode '' '' \\
          bronze_example main example-secret 0 1 '' '' example-workspace
        calls "FAILED $_RECONCILE_FAILED"
        """
    )

    assert "RESULT 4711 configured" in calls
    assert calls[-1] == "FAILED 1"


@pytest.mark.parametrize(
    ("verdict", "reason"),
    [
        ("failed\tGitHub refused the token", "GitHub refused the token"),
        ("Traceback (most recent call last):", "The connection check failed."),
    ],
    ids=["reason-of-the-check", "unreadable-verdict"],
)
def test_a_failed_check_suspends_the_schedule_and_records_the_reason(run: Run, verdict: str, reason: str) -> None:
    run.verdict(verdict)

    code, calls = run()

    assert code == 0, "a credential the tenant typed wrong is not a failure of the tick"
    assert calls == ["CHECK", "LOCK", "SUSPEND", f"RESULT 4711 check_failed {reason}", "UNLOCK"]


@pytest.mark.parametrize(
    ("stub", "calls"),
    [
        ('reconcile_sources() { calls "SOURCE"; return 3; }', ["CHECK", "LOCK", "LIFT", "SOURCE", "UNLOCK"]),
        (
            'reconcile_connections() { calls "CONNECTION"; return 3; }',
            ["CHECK", "LOCK", "LIFT", "SOURCE", FORGET, "CONNECTION", "UNLOCK"],
        ),
    ],
    ids=["source-step", "connection-step"],
)
def test_a_busy_shared_object_lock_records_no_result_and_does_not_suspend(
    run: Run, stub: str, calls: list[str]
) -> None:
    code, made = run(stubs=stub)

    assert (code, made) == (0, calls)


TYPED_SPEC = {"page_size": {"type": "integer"}, "dry_run": {"type": "boolean"}, "org": {"type": "string"}}
SENT_CONFIG = """
ab_check_source() { calls "CHECK $(jq -c '{page_size, dry_run, org}' "$3")"; cat "$STATE/verdict"; }
reconcile_sources() { calls "SOURCE $(jq -c '{page_size, dry_run, org}' <<<"$2")"; printf 'noop\texample-source\n'; }
"""


@pytest.mark.parametrize("checked", [True, False], ids=["checked", "unchanged"])
def test_airbyte_gets_each_value_with_the_type_of_the_spec(run: Run, checked: bool) -> None:
    data = {"page_size": "50", "dry_run": "true", "org": "50"}
    run.data(data)
    run.spec(TYPED_SPEC)
    if not checked:
        encoded = {key: base64.b64encode(value.encode()).decode() for key, value in data.items()}
        run.airbyte(
            source=True,
            cfg_hash=hashlib.sha256(json.dumps(encoded, sort_keys=True, separators=(",", ":")).encode()).hexdigest(),
        )

    code, calls = run(stubs=SENT_CONFIG)

    typed = '{"page_size":50,"dry_run":true,"org":"50"}'
    assert code == 0
    assert [call for call in calls if call.startswith(("CHECK", "SOURCE"))] == (
        [f"CHECK {typed}", f"SOURCE {typed}"] if checked else [f"SOURCE {typed}"]
    )


def test_a_value_without_the_type_of_the_spec_stops_the_run_with_its_key(run: Run) -> None:
    run.data({"page_size": "fifty"})
    run.spec(TYPED_SPEC)

    code, calls = run()

    assert (code, calls) == (
        0,
        ["LOCK", "SUSPEND", "RESULT 4711 check_failed The field page_size needs a whole number.", "UNLOCK"],
    )


def test_a_failed_spec_read_records_no_result(run: Run) -> None:
    code, calls = run(stubs="ab_source_definition_spec() { return 1; }")

    assert (code, calls) == (1, [])


REPUBLISHED = """
reconcile_definitions() { printf 'republish\\tminor\\texample-definition\\n'; }
reconcile_connections() { calls "CONNECTION"; printf 'patch_tags\\texample-connection\\tcatalog:older\\n'; }
reconcile_refresh_catalog() { calls "REFRESH"; }
reconcile_record_catalog() { calls "RECORD-CATALOG"; }
argo_resume_cronworkflow() { calls "RESUME"; }
"""


@pytest.mark.parametrize("source_id", ["", "main"], ids=["tick", "run-for-one-instance"])
def test_a_republish_with_a_failed_check_refreshes_nothing_and_syncs_nothing(run: Run, source_id: str) -> None:
    run.airbyte(source=True, cfg_hash="f" * 64)
    run.cronworkflow("4700")
    run.verdict("failed\tGitHub refused the token")

    code, calls = run(source_id=source_id, stubs=REPUBLISHED, trigger=True)

    assert code == 0
    assert calls == [
        "CHECK",
        "LOCK",
        "SUSPEND",
        "LABEL insight.cyberfabric.com/secret-revision-",
        "RESULT 4711 check_failed GitHub refused the token",
        "UNLOCK",
    ], "a label that stays would say that the CronWorkflow runs on applied settings"


def bundle_run(run: Run, *, failed: str, source_id: str = "main") -> list[str]:
    def row(connector: str, secret: str) -> str:
        return "\t".join([connector, str(run.root), "1", "nocode", "", "", "bronze_example", "main", secret, "hash"])

    plan = "\n".join(
        [
            row("example-bundled", "example/shared"),
            row("example-own", "example/own"),
            row("example-connector", "example/shared"),
            row("example-other", "example/other"),
        ]
    )
    _, calls = run.script(
        f"""
        connector_schedules_read() {{ :; }}
        _reconcile_mark_colliding_connectors() {{ :; }}
        reconcile_remove_instance() {{ calls "REMOVE $2"; }}
        reconcile_prune_removed_instances() {{ :; }}
        reconcile_sweep_orphan_schedules() {{ :; }}
        reconcile_gc_orphans() {{ :; }}
        reconcile_definitions() {{ printf 'noop\\tnone\\t%s\\n' "$2"; }}
        ab_check_source() {{
          calls "CHECK $2"
          [[ "$2" != {shlex.quote(failed)} ]] && printf 'passed\\n' || printf 'failed\\tThe token has no permission.\\n'
        }}
        argo_applied_revision() {{ :; }}
        argo_label_revision() {{ :; }}
        argo_suspend_unapplied_settings() {{ calls "SUSPEND $1"; }}
        sweep_record_result() {{ local reason; reason="$(cat)"; calls "RESULT $1 $4${{reason:+ $reason}}"; }}
        argo_settle_bundles() {{ calls "SETTLE $(sort | tr '\\t\\n' ' ;')"; }}
        _reconcile_tenant {shlex.quote(plan)} 0 1 {"example-connector main" if source_id else "'' ''"}
        """
    )
    return [call for call in calls if call.split()[0] in ("CHECK", "SUSPEND", "RESULT", "SETTLE", "REMOVE")]


def test_a_run_for_one_instance_checks_the_main_then_its_bundled_connectors_then_settles_the_group(run: Run) -> None:
    assert bundle_run(run, failed="example-bundled") == [
        "CHECK example-connector",
        "RESULT example-connector configured",
        "CHECK example-bundled",
        "SUSPEND example-bundled",
        "RESULT example-bundled check_failed The token has no permission.",
        "SETTLE example-bundled main example/shared;example-connector main example/shared;",
        "REMOVE example-connector",
    ]


def test_source_ids_that_are_equal_as_numbers_name_different_bundles(run: Run) -> None:
    plan = "\n".join(
        "\t".join([connector, "dir", "1", "nocode", "", "", "bronze_example", source_id, secret, "hash"])
        for source_id, secret in (("07", "7"), ("7", "7.0"))
        for connector in ("example-connector", "example-bundled")
    )

    _, calls = run.script(f'_reconcile_bundle_rows {shlex.quote(plan)} example-connector 07 | cut -f1,8 >> "$CALLS"')

    assert calls == ["example-connector\t07", "example-bundled\t07"]


def test_a_tick_settles_every_part_of_its_plan_after_the_last_check(run: Run) -> None:
    calls = bundle_run(run, failed="", source_id="")

    assert len([call for call in calls if call.startswith("CHECK")]) == 4
    assert calls[-1] == (
        "SETTLE example-bundled main example/shared;example-connector main example/shared;"
        "example-other main example/other;example-own main example/own;"
    )


def test_a_later_passed_check_lifts_the_settings_unapplied_mark_and_provisions_in_full(run: Run) -> None:
    run.airbyte(source=True, cfg_hash="f" * 64)
    run.cronworkflow("4700")
    catalog_older_than_the_definition = REPUBLISHED.replace("republish", "noop")

    code, calls = run(source_id="", stubs=catalog_older_than_the_definition, trigger=True)

    assert code == 0
    assert calls == [
        "CHECK",
        "LOCK",
        "LIFT",
        "SOURCE",
        FORGET,
        "CONNECTION",
        "REFRESH",
        "APPLY",
        "RESUME",
        "RECORD-CATALOG",
        "TRIGGER",
        "RESULT 4711 configured",
        "LABEL insight.cyberfabric.com/secret-revision=4711",
        "UNLOCK",
    ]


def test_an_airbyte_error_on_the_check_call_records_no_result_and_leaves_the_revision_for_the_next_tick(
    run: Run,
) -> None:
    run.cronworkflow("4700")

    code, calls = run(stubs='ab_check_source() { calls "CHECK"; return 1; }')

    assert (code, calls) == (1, ["CHECK"])


@pytest.mark.parametrize("failure", ["check", "provisioning"])
def test_a_failure_that_could_not_suspend_the_schedule_records_no_result(run: Run, failure: str) -> None:
    if failure == "check":
        run.verdict("failed\tGitHub refused the token")
    else:
        run.fail("apply_rc", 1)
    run.fail("suspend_rc", 1)

    _, calls = run()

    assert not [call for call in calls if call.startswith("RESULT")], "a Failing state must mean a suspended schedule"
    assert calls[-2:] == ["SUSPEND", "UNLOCK"]


def test_a_settings_unapplied_mark_that_could_not_be_lifted_provisions_nothing(run: Run) -> None:
    run.fail("lift_rc", 1)

    code, calls = run()

    assert (code, calls) == (1, ["CHECK", "LOCK", "LIFT", "UNLOCK"])


@pytest.mark.parametrize("revision_under_lock", ["4712", ""], ids=["rewritten", "deleted"])
def test_a_revision_that_changed_before_the_lock_ends_the_run_without_a_result(
    run: Run, revision_under_lock: str
) -> None:
    run.revisions("4711", revision_under_lock)

    code, calls = run()

    assert code == 0
    assert calls == ["CHECK", "LOCK", "UNLOCK"]


HARNESS_KUBECTL = """
eval "$(declare -f kubectl | sed '1s/^kubectl /harness_kubectl /')"
"""


@pytest.mark.parametrize(
    ("answer", "code"),
    [("return 1", 1), (":", 0), ("""printf '{"data": {}}'""", 1)],
    ids=["unreadable", "deleted", "no-revision"],
)
def test_a_secret_the_run_cannot_read_whole_changes_nothing(run: Run, answer: str, code: int) -> None:
    run.airbyte(source=True)
    stub = (
        HARNESS_KUBECTL
        + f"""
    kubectl() {{ case "$*" in *' get secret '*) {answer} ;; *) harness_kubectl "$@" ;; esac; }}
    """
    )

    result, calls = run(source_id="", stubs=stub)

    assert (result, calls) == (code, [])


def test_the_check_is_decided_by_the_config_of_the_secret_the_run_read(run: Run) -> None:
    run.airbyte(source=True)
    run.cronworkflow("4711")
    rewritten = (
        HARNESS_KUBECTL
        + """
    kubectl() {
      case "$*" in
        *' get secret '*) printf '{"metadata": {"resourceVersion": "4712"}, "data": {"token": "bmV3"}}' ;;
        *) harness_kubectl "$@" ;;
      esac
    }
    """
    )

    _, calls = run(source_id="", stubs=rewritten)

    assert calls[:2] == ["CHECK", "LOCK"], "the connection carries the cfg-hash of the config before the write"
    assert "RESULT 4712 configured" in calls


MANAGED_BY = "insight.cyberfabric.com/managed-by"
API_MADE = {MANAGED_BY: "connectors-api"}


@pytest.mark.parametrize(
    ("secret_labels", "job_labels", "made_by"),
    [({}, API_MADE, None), ({}, {}, None), (API_MADE, {}, "connectors-api"), (API_MADE, API_MADE, "connectors-api")],
    ids=["operator-takes-over", "operator", "api-takes-over", "api"],
)
@pytest.mark.parametrize("applied", ["4700", "4711"], ids=["new-revision", "carried-revision"])
@pytest.mark.parametrize(
    ("verdict", "stub"),
    [
        ("passed", ""),
        ("failed\tThe token expired.", ""),
        ("passed", "valsec_check_secret() { printf token; return 2; }"),
    ],
    ids=["configured", "check-failed", "refused"],
)
def test_the_managed_by_label_names_the_maker_of_the_secret_that_gives_the_instance_now(
    run: Run,
    secret_labels: dict[str, str],
    job_labels: dict[str, str],
    made_by: str | None,
    applied: str,
    verdict: str,
    stub: str,
) -> None:
    run.airbyte(source=True, cfg_hash="f" * 64)
    run.verdict(verdict)
    job = run.state / "job-labels.json"
    job.write_text(
        json.dumps(
            {"insight.cyberfabric.com/tenant": TENANT, "insight.cyberfabric.com/secret-revision": applied, **job_labels}
        )
    )

    code, _ = run(source_id="", stubs=secret_labelled(secret_labels) + JOB_THAT_KEEPS_ITS_LABELS + stub)

    assert code == 0
    assert json.loads(job.read_text()).get(MANAGED_BY) == made_by


JOB_THAT_KEEPS_ITS_LABELS = """
eval "$(declare -f kubectl | sed '1s/^kubectl /labelled_secret_kubectl /')"
kubectl() {
  local labels="$STATE/job-labels.json" word
  case "$*" in
    *' get cronworkflow.argoproj.io/'*) jq '{metadata: {labels: .}}' "$labels" ;;
    *' label '*)
      for word in "${@:4}"; do
        case "$word" in
          insight.*=*) jq --arg k "${word%%=*}" --arg v "${word#*=}" '.[$k] = $v' "$labels" > "$labels.new" ;;
          insight.*-) jq --arg k "${word%-}" 'del(.[$k])' "$labels" > "$labels.new" ;;
          *) continue ;;
        esac
        mv "$labels.new" "$labels"
      done ;;
    *) labelled_secret_kubectl "$@" ;;
  esac
}
"""


def secret_labelled(labels: dict[str, str]) -> str:
    secret = json.dumps({"metadata": {"resourceVersion": "4711", "labels": labels}, "data": {}})
    return (
        HARNESS_KUBECTL
        + f"""
    kubectl() {{
      case "$*" in
        *' get secret '*) printf '%s' {shlex.quote(secret)} ;;
        *) harness_kubectl "$@" ;;
      esac
    }}
    """
    )


def test_a_secret_of_the_connector_secrets_namespace_is_read_there_each_time(run: Run) -> None:
    in_namespace = (
        HARNESS_KUBECTL
        + """
    kubectl() {
      case "$*" in
        '-n example-secrets get secret example-secret '*) harness_kubectl "$@" ;;
        *' get secret '*) return 1 ;;
        *) harness_kubectl "$@" ;;
      esac
    }
    """
    )

    code, calls = run(stubs=in_namespace, secret="example-secrets/example-secret")

    assert code == 0
    assert calls[-3:] == ["RESULT 4711 configured", "LABEL insight.cyberfabric.com/secret-revision=4711", "UNLOCK"]


@pytest.mark.parametrize(
    ("stub", "code", "reason"),
    [
        ("valsec_check_secret() { printf token; return 2; }", 0, "The required field token has no value."),
        (
            "reconcile_definitions() { printf 'noop\\tnone\\t\\n'; }",
            0,
            "The connector is not ready yet. Insight tries again automatically.",
        ),
        (
            "reconcile_definitions() { printf 'migrate\\tnone\\texample-definition\\n'; }",
            0,
            "The connector is being updated. Insight tries again automatically.",
        ),
        (
            "reconcile_definitions() { return 2; }",
            1,
            "This version of Insight cannot run this connector. Ask your operator.",
        ),
        ("reconcile_instance_settings() { return 2; }", 1, "The settings of this connector are not valid."),
        (
            'python3() { [[ "$1" != *compose_source_config.py ]] || return 1; command python3 "$@"; }',
            1,
            "Insight cannot prepare the settings of this connector. Ask your operator.",
        ),
    ],
    ids=[
        "field-missing",
        "definition-not-ready",
        "definition-migrates",
        "definition-unpublishable",
        "settings-invalid",
        "config-unbuildable",
    ],
)
def test_a_run_that_stops_before_the_check_records_why(run: Run, stub: str, code: int, reason: str) -> None:
    result, calls = run(stubs=stub)

    assert (result, calls) == (code, ["LOCK", "SUSPEND", f"RESULT 4711 check_failed {reason}", "UNLOCK"])


@pytest.mark.parametrize(
    "stub",
    [
        "valsec_check_secret() { printf token; return 2; }",
        "reconcile_definitions() { printf 'noop\\tnone\\t\\n'; }",
        "reconcile_definitions() { printf 'migrate\\tnone\\texample-definition\\n'; }",
    ],
    ids=["field-missing", "definition-not-ready", "definition-migrates"],
)
@pytest.mark.parametrize(("applied", "recorded"), [("4711", False), ("4700", True)], ids=["carried", "older"])
def test_a_tick_that_stops_before_the_check_records_only_a_revision_its_cronworkflow_does_not_carry(
    run: Run, stub: str, applied: str, recorded: bool
) -> None:
    run.airbyte(source=True)
    run.cronworkflow(applied)

    _, calls = run(source_id="", stubs=stub)

    changes = [call for call in calls if call.startswith(("RESULT", "LABEL"))]
    assert bool(changes) is recorded, changes


SECRET_READ_THAT_FAILS = (
    HARNESS_KUBECTL
    + r"""
kubectl() {
  case "$*" in
    *' get secret '*)
      local reads
      reads="$(( $(cat "$STATE/reads" 2>/dev/null || printf 0) + 1 ))"
      printf '%s' "$reads" > "$STATE/reads"
      [[ ",$FAILING_READS," != *",$reads,"* ]] || { printf 'Unable to connect to the server\n' >&2; return 1; }
      printf '{"metadata": {"resourceVersion": "4711"}, "data": %s}' "$SECRET_DATA" ;;
    *) harness_kubectl "$@" ;;
  esac
}
"""
)


@pytest.mark.parametrize("source_id", ["main", ""], ids=["run-for-one-instance", "tick"])
@pytest.mark.parametrize(
    ("data", "failing_reads", "results"),
    [
        ('{"token": "dG9rZW4="}', "2", []),
        ("{}", "", ["RESULT 4711 check_failed The required field token has no value."]),
        ('{"token": ""}', "", ["RESULT 4711 check_failed The required field token has no value."]),
    ],
    ids=["a-later-read-fails", "field-missing", "field-empty"],
)
def test_the_required_fields_are_checked_in_the_secret_the_run_read(
    run: Run, source_id: str, data: str, failing_reads: str, results: list[str]
) -> None:
    (run.root / "descriptor.yaml").write_text("name: example-connector\nsecret:\n  required_fields:\n    - token\n")
    stubs = f"""
    source "{ROOT}/lib/validate.sh"
    export SECRET_DATA={shlex.quote(data)} FAILING_READS={failing_reads}
    {SECRET_READ_THAT_FAILS}
    """

    _, calls = run(source_id=source_id, stubs=stubs)

    assert [call for call in calls if call.startswith("RESULT")] == results
    assert (run.state / "reads").read_text() == "2"


@pytest.mark.parametrize(
    ("version", "manifest", "read", "code"),
    [("not-semver", True, "printf 1.0.0", 2), ("2.0.0", False, "printf 1.0.0", 2), ("2.0.0", True, "return 1", 1)],
    ids=["version-not-semver", "manifest-missing", "airbyte-unreachable"],
)
def test_a_definition_this_release_cannot_publish_is_told_apart_from_a_failed_airbyte_call(
    tmp_path: Path, version: str, manifest: bool, read: str, code: int
) -> None:
    if manifest:
        (tmp_path / "connector.yaml").write_text("version: 1\n")
    script = f"""
    export INSIGHT_NAMESPACE=example CONNECTORS_DIR={shlex.quote(str(tmp_path))} AIRBYTE_URL=http://127.0.0.1:1
    source "{ROOT}/lib/reconcile.sh"
    log_line() {{ :; }}
    ab_workspace_id() {{ printf example-workspace; }}
    reconcile_find_custom_definition_id() {{ printf example-definition; }}
    ab_get_definition_description() {{ {read}; }}
    ab_builder_find_by_definition() {{ printf example-builder; }}
    ab_builder_update_active_manifest() {{ :; }}
    reconcile_definitions example-workspace example-connector {version} nocode {shlex.quote(str(tmp_path))}
    """
    env = {**os.environ, "PATH": f"{Path(sys.executable).parent}{os.pathsep}{os.environ['PATH']}"}

    result = subprocess.run(["bash", "-c", script], env=env, capture_output=True, text=True, check=False)

    assert result.returncode == code, result.stdout + result.stderr


def test_an_install_without_the_git_proxy_records_why_its_connector_stops(run: Run) -> None:
    (run.root / "descriptor.yaml").write_text("name: example-connector\nplatform_config:\n  git_proxy: true\n")

    _, calls = run(stubs="unset GIT_PROXY_URL GIT_PROXY_TOKEN")

    assert calls == [
        "LOCK",
        "SUSPEND",
        "RESULT 4711 check_failed This connector needs a setting that your operator has not configured. Ask your operator.",
        "UNLOCK",
    ]


@pytest.mark.parametrize(
    "stub",
    [
        "reconcile_definitions() { return 1; }",
        "reconcile_instance_settings() { return 1; }",
        "valsec_check_secret() { return 1; }",
    ],
    ids=["airbyte-unreachable", "settings-unread", "validation-broken"],
)
def test_a_step_that_failed_before_the_check_records_no_result(run: Run, stub: str) -> None:
    code, calls = run(stubs=stub)

    assert (code, calls) == (1, [])


@pytest.mark.parametrize(
    ("source_id", "tail"),
    [("", ["APPLY", "UNLOCK"]), ("main", ["APPLY", "RESULT 4711 configured", "UNLOCK"])],
    ids=["tick", "run-for-one-instance"],
)
def test_a_check_that_fails_after_another_run_configured_the_revision_keeps_it_configured(
    run: Run, source_id: str, tail: list[str]
) -> None:
    run.airbyte(source=True)
    run.cronworkflow("4711")
    configured = run.state / "configured"
    configured.mkdir()
    for name in ("sources.json", "connections.json", "cronworkflow"):
        (run.state / name).rename(configured / name)
    run.airbyte(source=False)
    run.verdict("failed\tThe connection check did not finish.")
    other_run_configures = (
        'ab_check_source() { calls "CHECK"; cp "$STATE/configured/"* "$STATE/"; cat "$STATE/verdict"; }'
    )

    code, calls = run(source_id=source_id, stubs=other_run_configures)

    assert code == 0
    assert calls == ["CHECK", "LOCK", "LIFT", "SOURCE", FORGET, "CONNECTION", *tail]


def test_an_unreadable_airbyte_after_a_failed_check_records_nothing(run: Run) -> None:
    run.verdict("failed\tGitHub refused the token")
    unreadable_after_check = """
    ab_check_source() { calls "CHECK"; printf 'broken' > "$STATE/connections.json"; cat "$STATE/verdict"; }
    """
    run.airbyte(source=True, cfg_hash="f" * 64)

    code, calls = run(stubs=unreadable_after_check)

    assert (code, calls) == (1, ["CHECK", "LOCK", "UNLOCK"])


@pytest.mark.parametrize(("source_id", "checked"), [("", False), ("main", True)], ids=["tick", "run-for-one-instance"])
def test_a_tick_past_its_check_budget_leaves_the_check_to_the_next_tick(
    run: Run, source_id: str, checked: bool
) -> None:
    code, calls = run(source_id=source_id, stubs="_RECONCILE_CHECK_SECS=$RECONCILE_TICK_CHECK_BUDGET_SECS")

    assert code == 0
    assert ("CHECK" in calls) is checked
    assert calls if checked else not calls


def test_the_checks_of_a_tick_leave_two_thirds_of_its_deadline_to_the_rest_of_the_tick(tmp_path: Path) -> None:
    cron = (ROOT.parents[2] / "charts/insight/templates/ingestion/reconcile-cron.yaml").read_text()
    (deadline,) = re.findall(r"activeDeadlineSeconds: (\d+)", cron)
    script = f"""
    export INSIGHT_NAMESPACE=example CONNECTORS_DIR={shlex.quote(str(tmp_path))} AIRBYTE_URL=http://127.0.0.1:1
    source "{ROOT}/lib/reconcile.sh"
    printf '%s %s %s' "$RECONCILE_TICK_CHECK_BUDGET_SECS" "$AB_SPEC_TIMEOUT_SECS" "$AB_CHECK_TIMEOUT_SECS"
    """
    result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=True)
    budget, spec_read, last_check = map(int, result.stdout.split())

    assert budget + spec_read + last_check <= int(deadline) // 3


def test_the_check_that_uses_up_the_budget_of_a_tick_names_its_instance(run: Run) -> None:
    slow_check = """
    RECONCILE_TICK_CHECK_BUDGET_SECS=1
    ab_check_source() { calls "CHECK"; sleep 1; cat "$STATE/verdict"; }
    log_line() { [[ "$1" != WARN ]] || calls "$*"; }
    """

    _, calls = run(source_id="", stubs=slow_check)

    assert (
        "WARN example-connector: The check of instance main used up the check budget of this tick. "
        "The next tick does the later checks." in calls
    )


def test_a_later_instance_is_checked_within_one_turn_while_an_earlier_one_keeps_failing_slowly(tmp_path: Path) -> None:
    run = Run(tmp_path)
    plan = "\n".join(
        "\t".join(
            ["example-connector", str(tmp_path), "1", "nocode", "", "", "bronze_example"]
            + [source_id, "example-secret", "example-hash", TENANT]
        )
        for source_id in ("a-first", "b-second")
    )
    ticks_of_one_turn = f"""
    RECONCILE_TICK_CHECK_BUDGET_SECS=1
    ab_check_source() {{
      local id
      id="$(jq -r .insight_source_id "$3")"
      calls "CHECK $id"
      [[ "$id" != a-first ]] || sleep 1
      printf 'failed\\tThe connection check did not finish.\\n'
    }}
    date() {{ printf '%s\\n' "$(( quarter * 900 ))"; }}
    disc_load_instances() {{ printf '%s\\n' {shlex.quote(plan)}; }}
    log_init() {{ :; }}
    log_close() {{ :; }}
    log_run_summary() {{ :; }}
    ab_destination_credentials_init() {{ :; }}
    ab_destination_credentials_close() {{ :; }}
    connector_schedules_read() {{ :; }}
    reconcile_migrate_definitions() {{ :; }}
    _reconcile_mark_colliding_connectors() {{ :; }}
    reconcile_prune_removed_instances() {{ :; }}
    reconcile_sweep_orphan_schedules() {{ :; }}
    reconcile_gc_orphans() {{ :; }}
    _reconcile_remove_api_instances_without_secrets() {{ :; }}
    argo_warn_foreign_tenant_cronworkflows() {{ :; }}
    sweep_run() {{ :; }}
    for quarter in $(seq 4001 4007); do
      reconcile_run
      ! grep -q 'CHECK b-second' "$CALLS" || break
    done
    """

    _, calls = run.script(ticks_of_one_turn)

    checks = [call for call in calls if call.startswith("CHECK")]
    assert "CHECK b-second" in checks, f"seven ticks are one turn of the ring of two instances: {checks}"


def test_a_tick_checks_an_instance_without_a_result_before_the_instances_whose_settings_are_unapplied(
    tmp_path: Path,
) -> None:
    run = Run(tmp_path)
    plan = "\n".join(
        "\t".join(
            ["example-connector", str(tmp_path), "1", "nocode", "", "", "bronze_example"]
            + [source_id, "example-secret", "example-hash", TENANT]
        )
        for source_id in ("a-failing", "b-new", "c-failing")
    )
    ticks = f"""
    RECONCILE_TICK_CHECK_BUDGET_SECS=1
    ab_check_source() {{
      local id
      id="$(jq -r .insight_source_id "$3")"
      calls "CHECK $id"
      [[ "$id" == b-new ]] || sleep 1
      printf 'failed\\tThe connection check did not finish.\\n'
    }}
    argo_unapplied_instances() {{ printf 'example-connector\\ta-failing\\nexample-connector\\tc-failing\\n'; }}
    date() {{ printf '%s\\n' "$(( quarter * 900 ))"; }}
    disc_load_instances() {{ printf '%s\\n' {shlex.quote(plan)}; }}
    log_init() {{ :; }}
    log_close() {{ :; }}
    log_run_summary() {{ :; }}
    ab_destination_credentials_init() {{ :; }}
    ab_destination_credentials_close() {{ :; }}
    connector_schedules_read() {{ :; }}
    reconcile_migrate_definitions() {{ :; }}
    _reconcile_mark_colliding_connectors() {{ :; }}
    reconcile_prune_removed_instances() {{ :; }}
    reconcile_sweep_orphan_schedules() {{ :; }}
    reconcile_gc_orphans() {{ :; }}
    _reconcile_remove_api_instances_without_secrets() {{ :; }}
    argo_warn_foreign_tenant_cronworkflows() {{ :; }}
    sweep_run() {{ :; }}
    for quarter in $(seq 4001 4004); do
      calls TICK
      reconcile_run
    done
    """

    _, calls = run.script(ticks)

    firsts = [calls[index + 1] for index, call in enumerate(calls) if call == "TICK"]
    assert firsts == ["CHECK b-new"] * 4, f"each tick checks the new instance first: {calls}"


def test_the_check_budget_spans_every_tenant_of_a_tick(tmp_path: Path) -> None:
    script = f"""
    export INSIGHT_NAMESPACE=example CONNECTORS_DIR={shlex.quote(str(tmp_path))} AIRBYTE_URL=http://127.0.0.1:1
    source "{ROOT}/lib/reconcile.sh"
    log_line() {{ :; }}
    _reconcile_tenant() {{ _RECONCILE_CHECK_SECS=$(( _RECONCILE_CHECK_SECS + 120 )); }}
    _reconcile_isolated_tenant example-tenant-a
    _reconcile_isolated_tenant example-tenant-b
    printf '%s' "$_RECONCILE_CHECK_SECS"
    """
    result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)

    assert result.stdout == "240", result.stderr


@pytest.mark.parametrize("rc", [3, 1], ids=["busy", "unreachable"])
def test_a_run_without_the_lock_ends_without_a_result(run: Run, rc: int) -> None:
    run.fail("lock_rc", rc)

    code, calls = run()

    assert code == (0 if rc == 3 else 1)
    assert calls == ["CHECK", "LOCK"]


def test_a_tick_owes_no_result_for_the_revision_its_cronworkflow_carries(run: Run) -> None:
    run.airbyte(source=True)
    run.cronworkflow("4711")

    code, calls = run(source_id="")

    assert code == 0
    assert calls == ["LOCK", "LIFT", "SOURCE", FORGET, "CONNECTION", "APPLY", "UNLOCK"]


@pytest.mark.parametrize("applied", ["4700", None], ids=["older-revision", "no-cronworkflow"])
def test_a_tick_records_a_revision_that_the_cronworkflow_does_not_carry(run: Run, applied: str | None) -> None:
    run.airbyte(source=True)
    if applied is not None:
        run.cronworkflow(applied)

    code, calls = run(source_id="")

    assert code == 0
    assert "CHECK" not in calls, "a write that changes no config field gets no new check"
    assert calls[-3:] == ["RESULT 4711 configured", "LABEL insight.cyberfabric.com/secret-revision=4711", "UNLOCK"]


def test_a_changed_config_is_checked_again(run: Run) -> None:
    run.airbyte(source=True, cfg_hash="f" * 64)
    run.cronworkflow("4711")

    _, calls = run(source_id="")

    assert calls[0] == "CHECK"


def test_a_result_the_ledger_did_not_take_leaves_the_label_for_the_next_tick(run: Run) -> None:
    run.airbyte(source=True)
    run.cronworkflow("4700")

    code, calls = run(source_id="", stubs="sweep_record_result() { cat >/dev/null; return 1; }")

    assert code == 0
    assert not [call for call in calls if call.startswith("LABEL")]


def test_an_unreadable_config_hash_comparison_checks_nothing_and_changes_nothing(run: Run) -> None:
    run.airbyte(source=True)
    failing_drift = """
    python3() { [[ "$1" != *tag_drift_check.py ]] || return 1; command python3 "$@"; }
    """

    code, calls = run(stubs=failing_drift)

    assert code == 1
    assert calls == []


def test_a_failed_provisioning_records_a_failure_and_clears_the_applied_revision(run: Run) -> None:
    run.airbyte(source=True)
    run.cronworkflow("4711")
    run.fail("apply_rc", 1)

    code, calls = run(source_id="")

    assert code == 1
    assert calls[-4:] == [
        "SUSPEND",
        "LABEL insight.cyberfabric.com/secret-revision-",
        "RESULT 4711 provisioning_failed",
        "UNLOCK",
    ], "a connector syncs only on settings that are applied"


@pytest.mark.parametrize(
    ("kubectl", "verdict", "tail"),
    [
        ("*' get cronworkflow.argoproj.io/'*) return 1 ;;", "passed", ["APPLY", "UNLOCK"]),
        (
            """*' label '*) calls "LABEL ${*: -1}"; return 1 ;;""",
            "failed\tGitHub refused the token",
            ["LABEL insight.cyberfabric.com/secret-revision-", "UNLOCK"],
        ),
    ],
    ids=["label-unread", "label-kept"],
)
def test_a_failure_is_recorded_only_once_the_cronworkflow_no_longer_carries_the_revision(
    run: Run, kubectl: str, verdict: str, tail: list[str]
) -> None:
    run.airbyte(source=True, cfg_hash="f" * 64)
    run.cronworkflow("4711")
    run.fail("apply_rc", 1)
    run.verdict(verdict)
    unreliable = (
        HARNESS_KUBECTL
        + f"""
    kubectl() {{ case "$*" in {kubectl} *) harness_kubectl "$@" ;; esac; }}
    """
    )

    _, calls = run(source_id="", stubs=unreliable)

    assert not [call for call in calls if call.startswith("RESULT")], "the next tick decides again"
    assert calls[-len(tail) :] == tail


def test_a_dry_run_checks_nothing_locks_nothing_and_records_nothing(run: Run) -> None:
    code, calls = run(dry_run=True)

    assert code == 0
    assert not {"CHECK", "LOCK", "UNLOCK"} & set(calls)
    assert not [call for call in calls if call.startswith(("RESULT", "LABEL"))]


LEASE = """
import sys
from pathlib import Path

log = Path(sys.argv[0]).with_name("lease.log")
reply = Path(sys.argv[0]).with_name("reply").read_text()
print(reply, flush=True)
if reply.startswith("held"):
    sys.stdin.read()
    log.write_text(log.read_text() + "released\\n" if log.exists() else "released\\n")
sys.exit(3 if reply == "busy" else 0)
"""


@pytest.mark.parametrize(("reply", "code"), [("held 42", 0), ("busy", 3), ("", 1)])
def test_the_lease_holds_the_lock_until_the_run_releases_it(tmp_path: Path, reply: str, code: int) -> None:
    (tmp_path / "schedule_lock.py").write_text(LEASE)
    (tmp_path / "reply").write_text(reply)
    script = f"""
    export INSIGHT_NAMESPACE=example CONNECTORS_DIR={shlex.quote(str(tmp_path))}
    export AIRBYTE_URL=http://127.0.0.1:1 CONNECTOR_SCHEDULES_DB_NAME=example
    source "{ROOT}/lib/reconcile.sh"
    _RECONCILE_PY_DIR={shlex.quote(str(tmp_path))}
    rc=0
    reconcile_lock_instance example-connector main || rc=$?
    printf 'rc=%s session=%s released=%s\\n' "$rc" "${{RECONCILE_INSTANCE_LOCK_SESSION:-}}" "$(cat lease.log 2>/dev/null)"
    reconcile_unlock_instance
    printf 'session=%s released=%s\\n' "${{RECONCILE_INSTANCE_LOCK_SESSION:-}}" "$(cat {shlex.quote(str(tmp_path))}/lease.log 2>/dev/null)"
    """
    result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False, cwd=tmp_path)

    held = code == 0
    assert result.stdout.splitlines() == [
        f"rc={code} session={'42' if held else ''} released=",
        f"session= released={'released' if held else ''}",
    ], result.stderr


def test_a_lease_that_never_answers_is_ended_and_the_run_holds_no_lock(tmp_path: Path) -> None:
    (tmp_path / "schedule_lock.py").write_text("import time\ntime.sleep(60)\n")
    script = f"""
    export INSIGHT_NAMESPACE=example CONNECTORS_DIR={shlex.quote(str(tmp_path))}
    export AIRBYTE_URL=http://127.0.0.1:1 CONNECTOR_SCHEDULES_DB_NAME=example
    source "{ROOT}/lib/reconcile.sh"
    _RECONCILE_PY_DIR={shlex.quote(str(tmp_path))} RECONCILE_LOCK_REPLY_SECS=1
    rc=0
    reconcile_lock_instance example-connector main || rc=$?
    printf 'rc=%s holder=%s\\n' "$rc" "${{_RECONCILE_LOCK_PID:-}}"
    """
    result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False, timeout=30)

    assert result.stdout == "rc=1 holder=\n", result.stderr


CURL = r"""#!/usr/bin/env bash
url="${!#}"
call="$STATE/${url##*/}"
printf '%s\n' "$@" > "$call.args"
cat > "$call.body"
cat "$call.answer"
exit "$(cat "$call.rc")"
"""
SPEC = json.dumps({"connectionSpecification": {"properties": {"token": {"airbyte_secret": True}, "org": {}}}})


def check_source(tmp_path: Path, check: tuple[str, int], spec: tuple[str, int]) -> tuple[str, list[dict[str, Any]]]:
    stdout, logs, _ = check_source_run(tmp_path, check, spec)
    return stdout, logs


def check_source_run(
    tmp_path: Path, check: tuple[str, int], spec: tuple[str, int]
) -> tuple[str, list[dict[str, Any]], int]:
    (tmp_path / "bin").mkdir()
    (tmp_path / "bin" / "curl").write_text(CURL)
    (tmp_path / "bin" / "curl").chmod(0o755)
    for call, (answer, rc) in {"check_connection": check, "get": spec}.items():
        (tmp_path / f"{call}.answer").write_text(answer)
        (tmp_path / f"{call}.rc").write_text(str(rc))
    (tmp_path / "config.json").write_text(json.dumps({"token": "fixture-token-value", "org": "example-org"}))
    script = f"""
    export INSIGHT_NAMESPACE=example CONNECTORS_DIR={shlex.quote(str(tmp_path))} AIRBYTE_URL=http://airbyte.example
    source "{ROOT}/lib/reconcile.sh"
    ab__token_for_request() {{ printf 'example-bearer'; }}
    spec="$(ab_source_definition_spec example-workspace example-definition)" || exit 1
    ab_check_source example-workspace example-definition {shlex.quote(str(tmp_path / "config.json"))} <(printf '%s' "$spec")
    """
    result = subprocess.run(
        ["bash", "-c", script],
        env={
            **os.environ,
            "PATH": f"{tmp_path / 'bin'}{os.pathsep}{Path(sys.executable).parent}{os.pathsep}{os.environ['PATH']}",
            "STATE": str(tmp_path),
        },
        capture_output=True,
        text=True,
        check=False,
    )
    return result.stdout, [json.loads(line) for line in result.stderr.splitlines()], result.returncode


@pytest.mark.parametrize(
    ("answer", "rc", "verdict"),
    [
        ('{"status": "succeeded", "jobInfo": {"succeeded": true}}\n200', 0, "passed"),
        (
            '{"status": "failed", "message": "GitHub refused fixture-token-value", "jobInfo": {"succeeded": true}}\n200',
            0,
            "failed\tThe connection check failed.",
        ),
        ("\n000", 28, "failed\tThe connection check did not finish."),
    ],
    ids=["passed", "failed", "timed-out"],
)
def test_the_check_asks_airbyte_for_the_merged_config_within_five_minutes(
    tmp_path: Path, answer: str, rc: int, verdict: str
) -> None:
    stdout, logs = check_source(tmp_path, (answer, rc), (SPEC, 0))

    assert stdout == verdict + "\n"
    assert not logs
    args = (tmp_path / "check_connection.args").read_text().splitlines()
    assert args[args.index("--max-time") + 1] == "300"
    assert args[-1] == "http://airbyte.example/api/v1/scheduler/sources/check_connection"
    assert json.loads((tmp_path / "check_connection.body").read_text()) == {
        "workspaceId": "example-workspace",
        "sourceDefinitionId": "example-definition",
        "connectionConfiguration": {"token": "fixture-token-value", "org": "example-org"},
    }


@pytest.mark.parametrize(
    ("answer", "rc", "status"),
    [
        ('{"message": "boom"}\n500', 0, 500),
        ('{"message": "busy"}\n503', 0, 503),
        ("\n000", 7, 0),
        ('{"message": "token"}\n401', 0, 401),
        ('{"message": "denied"}\n403', 0, 403),
        ('{"message": "slow"}\n408', 0, 408),
        ('{"message": "limit"}\n429', 0, 429),
    ],
    ids=["server-error", "unavailable", "no-answer", "unauthorized", "forbidden", "request-timeout", "rate-limit"],
)
def test_an_airbyte_error_on_the_check_call_is_logged_for_the_operator_and_gives_no_verdict(
    tmp_path: Path, answer: str, rc: int, status: int
) -> None:
    stdout, logs, code = check_source_run(tmp_path, (answer, rc), (SPEC, 0))

    assert (stdout, code) == ("", 1)
    assert [(line["level"], line["http_status"], line["definition_id"]) for line in logs] == [
        ("error", status, "example-definition")
    ]


@pytest.mark.parametrize("status", [400, 404, 422])
def test_a_refused_check_call_is_a_failed_check_with_the_fixed_reason(tmp_path: Path, status: int) -> None:
    answer = f'{{"message": "invalid config fixture-token-value"}}\n{status}'

    stdout, logs, code = check_source_run(tmp_path, (answer, 0), (SPEC, 0))

    assert (stdout, code) == ("failed\tThe connection check failed.\n", 0)
    assert [(line["level"], line["http_status"]) for line in logs] == [("warn", status)]


def test_a_run_reads_the_spec_of_each_definition_once(tmp_path: Path) -> None:
    (tmp_path / "bin").mkdir()
    (tmp_path / "bin" / "curl").write_text(
        '#!/usr/bin/env bash\nbody="$(cat)"\nprintf \'%s\\n\' "$body" >> "$STATE/spec-calls"\n'
        "[[ \"$body\" != *def-c* ]] || exit 22\nprintf '%s' '" + SPEC + "'\n"
    )
    (tmp_path / "bin" / "curl").chmod(0o755)
    script = f"""
    export INSIGHT_NAMESPACE=example CONNECTORS_DIR={shlex.quote(str(tmp_path))} AIRBYTE_URL=http://airbyte.example
    source "{ROOT}/lib/reconcile.sh"
    {sync_user(tmp_path / "sync-user")}
    ab__token_for_request() {{ printf 'example-bearer'; }}
    ab_destination_credentials_init || exit 1
    for definition in def-a def-a def-b def-c def-c; do
      (ab_source_definition_spec example-workspace "$definition") > "$STATE/spec-$definition" 2>/dev/null \\
        || printf 'failed %s\\n' "$definition"
    done
    ab_destination_credentials_close
    """
    env = {
        **os.environ,
        "PATH": f"{tmp_path / 'bin'}{os.pathsep}{Path(sys.executable).parent}{os.pathsep}{os.environ['PATH']}",
        "STATE": str(tmp_path),
    }

    result = subprocess.run(["bash", "-c", script], env=env, capture_output=True, text=True, check=False)

    assert result.stdout == "failed def-c\nfailed def-c\n", result.stderr
    calls = [json.loads(line)["sourceDefinitionId"] for line in (tmp_path / "spec-calls").read_text().splitlines()]
    assert calls == ["def-a", "def-b", "def-c", "def-c"]
    assert (tmp_path / "spec-def-a").read_text() == SPEC


SPEC_READ_FAILED = {
    "level": "error",
    "msg": "The spec read of the source definition failed. The run records no result, and the next tick reads it again.",
    "definition_id": "example-definition",
}


@pytest.mark.parametrize(
    ("spec", "verdict", "warnings"),
    [
        ((SPEC, 0), "failed\tGitHub refused the token for example-org\n", []),
        (('{"message": "not a spec"}', 0), "failed\tThe connection check failed.\n", []),
        (("", 22), "", [SPEC_READ_FAILED]),
    ],
    ids=["spec-read", "spec-unparsable", "spec-read-failed"],
)
def test_a_check_reason_hides_the_secret_fields_of_the_definition_spec_and_every_value_without_it(
    tmp_path: Path, spec: tuple[str, int], verdict: str, warnings: list[dict[str, str]]
) -> None:
    message = "GitHub refused the token for example-org"
    check = (json.dumps({"status": "failed", "message": message}) + "\n200", 0)

    stdout, logs = check_source(tmp_path, check, spec)

    assert stdout == verdict
    assert [{key: line.get(key) for key in SPEC_READ_FAILED} for line in logs] == warnings
    args = (tmp_path / "get.args").read_text().splitlines()
    assert args[args.index("--max-time") + 1] == "30"
    assert args[-1] == "http://airbyte.example/api/v1/source_definition_specifications/get"
    assert json.loads((tmp_path / "get.body").read_text()) == {
        "workspaceId": "example-workspace",
        "sourceDefinitionId": "example-definition",
    }
