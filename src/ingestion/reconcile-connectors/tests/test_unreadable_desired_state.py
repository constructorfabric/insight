"""What a tick does when it cannot read what the install is supposed to have.

Every destructive path in the loop is driven by absence — a connector with no
row in the plan has its sources deleted, an instance with no row has its own
deleted. So a plan that is short for any reason other than "the operator removed
it" is the one input that can cost an install its data, and the only safe answer
is to reconcile nothing at all.

Drives the real `reconcile_run` with its collaborators replaced, so what is
asserted is the branch the loop actually takes.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import json
import os
import subprocess
from pathlib import Path

import pytest
from reconcile_inputs import NO_SYNC_SCHEDULES, sync_user

ROOT = Path(__file__).resolve().parents[1]

#: Everything `reconcile_run` reaches for, answering harmlessly and recording
#: that it was called. Only the plan read is varied per case.
STUBS = """
connector_schedules_read() { _CONNECTOR_SCHEDULES_STATUS=ok; _CONNECTOR_SCHEDULES_RESULT='{"schedules":[]}'; }
log_init()          { :; }
log_close()         { :; }
log_run_summary()   { :; }
log_line()          { printf '%s\\n' "$*" >&2; }
log_event()         { :; }
reconcile__log()    { printf '%s\\n' "$*" >&2; }
sweep_run()         { :; }
reconcile_gc_orphans()             { printf 'GC\\n' >> "$CALLS"; }
reconcile_prune_removed_instances() { printf 'PRUNE\\n' >> "$CALLS"; }
reconcile_sweep_orphan_schedules()   { printf 'SCHEDULE SWEEP\\n' >> "$CALLS"; }
reconcile_cascade_delete()          { printf 'CASCADE %s\\n' "$1" >> "$CALLS"; }
_reconcile_one_connector()          { printf 'RECONCILE %s\\n' "$1" >> "$CALLS"; }
ab_workspace_id()                   { printf example-workspace; }
"""


def run_tick(loader: str, tmp_path: Path, stubs: str = "", args: str = '"" ""') -> tuple[int, list[str], str]:
    calls = tmp_path / "calls"
    script = f"""
    set -uo pipefail
    export INSIGHT_NAMESPACE=insight
    export CONNECTORS_DIR="{ROOT}/../connectors"
    export AIRBYTE_URL=http://127.0.0.1:1
    export CALLS="{calls}"
    source "{ROOT}/lib/reconcile.sh"
    {STUBS}
    {NO_SYNC_SCHEDULES}
    {sync_user(tmp_path / "sync-user")}
    disc_load_instances() {{ {loader}; }}
    {stubs}
    reconcile_run 0 1 0 {args}
    """
    result = subprocess.run(
        ["bash", "-c", script],
        capture_output=True,
        text=True,
        check=False,
        env={key: value for key, value in os.environ.items() if not key.startswith("CONNECTOR_SCHEDULES_DB_")},
    )
    recorded = calls.read_text(encoding="utf-8").splitlines() if calls.exists() else []
    return result.returncode, recorded, result.stderr


class TestAnUnreadableDesiredStateReconcilesNothing:
    def test_no_connector_is_touched(self, tmp_path: Path) -> None:
        """Not one cascade, not one instance, not one removal pass. A read that
        failed answers "no Secret" for every connector at once, and that answer
        deletes every source the install has."""
        code, calls, _ = run_tick("return 1", tmp_path)

        assert calls == [], f"the tick acted on an unreadable plan: {calls}"
        assert code == 2, "and it must report itself failed, not quietly succeed"

    def test_the_reason_reaches_the_log(self, tmp_path: Path) -> None:
        code, _, stderr = run_tick("return 1", tmp_path)

        assert code == 2
        assert "cannot read the connector Secrets" in stderr

    def test_two_secrets_claiming_one_instance_stop_the_tick(self, tmp_path: Path) -> None:
        """The plan builder refuses that input rather than picking a winner, and
        a refused plan is an unreadable one as far as the loop is concerned."""
        code, calls, _ = run_tick("return 3", tmp_path)

        assert calls == []
        assert code == 2


class TestAReadableDesiredStateIsActedOn:
    def test_every_planned_instance_reaches_the_loop(self, tmp_path: Path) -> None:
        """The other half of the guard: a plan that read fine is not skipped."""
        plan = "\\n".join(
            [
                "alpha\\tdir\\t1\\tnocode\\t\\t\\tbronze_alpha\\tmain\\tsecret-a\\thash\\texample-tenant",
                "alpha\\tdir\\t1\\tnocode\\t\\t\\tbronze_alpha\\tsecond\\tsecret-b\\thash\\texample-tenant",
                "beta\\tdir\\t1\\tnocode\\t\\t\\tbronze_beta\\t\\t\\t\\texample-tenant",
            ]
        )
        code, calls, stderr = run_tick(f"printf '%b\\n' '{plan}'", tmp_path)

        assert code == 0, stderr
        assert sorted(calls[:3]) == ["RECONCILE alpha", "RECONCILE alpha", "RECONCILE beta"]
        assert calls[3:] == ["PRUNE", "SCHEDULE SWEEP", "GC"]


def test_a_tenant_without_a_readable_airbyte_workspace_changes_nothing(tmp_path: Path) -> None:
    plan = "alpha\\tdir\\t1\\tnocode\\t\\t\\tbronze_alpha\\tmain\\tsecret-a\\thash\\texample-tenant"

    code, calls, stderr = run_tick(f"printf '%b\\n' '{plan}'", tmp_path, "ab_workspace_id() { return 1; }")

    assert (code, calls) == (2, [])
    assert "read of the Airbyte workspace failed" in stderr


SECRETS_NAMESPACE = "insight-connector-secrets"
NO_SECRET_PLAN = "alpha\\tdir\\t1\\tnocode\\t\\t\\tbronze_alpha\\t\\t\\t\\texample-tenant"
LOGGED_ERRORS = """
_log_json() { [[ "$1" != ERROR ]] || printf 'ERROR %s %s\\n' "$4" "$3" >&2; }
"""


def logged_namespaces(stderr: str) -> list[str]:
    errors = [line.split(" ", 2) for line in stderr.splitlines() if line.startswith("ERROR {")]
    return [json.loads(fields).get("namespace", "") for _, fields, _ in errors]


def namespace_answer(rc: int, answer: str) -> str:
    return f"""
    export CONNECTOR_SECRETS_NAMESPACE={SECRETS_NAMESPACE}
    eval "$(declare -f kubectl | sed '1s/^kubectl /_listing_kubectl /')"
    kubectl() {{
      case "$*" in
        "get namespace {SECRETS_NAMESPACE}"*) printf '%s\\n' '{answer}' >&2; return {rc} ;;
        *) _listing_kubectl "$@" ;;
      esac
    }}
    """


@pytest.mark.parametrize(
    "answer",
    [
        f'Error from server (NotFound): namespaces "{SECRETS_NAMESPACE}" not found',
        f'Error from server (Forbidden): namespaces "{SECRETS_NAMESPACE}" is forbidden',
    ],
    ids=["missing", "unreadable"],
)
@pytest.mark.parametrize("args", ['"" ""', '"alpha" "main"'], ids=["tick", "instance-run"])
def test_a_run_without_a_readable_connector_secrets_namespace_changes_nothing(
    tmp_path: Path, answer: str, args: str
) -> None:
    plan = "alpha\\tdir\\t1\\tnocode\\t\\t\\tbronze_alpha\\tmain\\tsecret-a\\thash\\texample-tenant"

    code, calls, stderr = run_tick(
        f"printf '%b\\n' '{plan}'", tmp_path, namespace_answer(1, answer) + LOGGED_ERRORS, args
    )

    assert (code, calls) == (2, []), stderr
    assert SECRETS_NAMESPACE in logged_namespaces(stderr), stderr
    assert "The connector Secrets namespace is missing or not readable. This run changes nothing." in stderr


def test_a_run_with_its_connector_secrets_namespace_goes_on(tmp_path: Path) -> None:
    plan = "alpha\\tdir\\t1\\tnocode\\t\\t\\tbronze_alpha\\tmain\\tsecret-a\\thash\\texample-tenant"

    code, calls, stderr = run_tick(f"printf '%b\\n' '{plan}'", tmp_path, namespace_answer(0, ""))

    assert code == 0, stderr
    assert calls[0] == "RECONCILE alpha"


def airbyte_sources(*definition_ids: str) -> str:
    sources = [
        {"sourceId": f"source-{index}", "name": f"{definition_id}-{index}", "sourceDefinitionId": definition_id}
        for index, definition_id in enumerate(definition_ids)
    ]
    definitions = [
        {"sourceDefinitionId": "alpha-definition", "name": "alpha", "custom": True},
        {"sourceDefinitionId": "marketplace-definition", "name": "marketplace", "custom": False},
    ]
    return f"""
    ab_list_sources() {{ printf '%s' '{json.dumps(sources)}'; }}
    ab_list_definitions() {{ printf '%s' '{json.dumps(definitions)}'; }}
    """


@pytest.mark.parametrize("airbyte", ["owned-source", "unreadable"])
def test_a_tick_without_any_connector_secret_removes_nothing_while_airbyte_can_hold_its_sources(
    tmp_path: Path, airbyte: str
) -> None:
    listing = airbyte_sources("alpha-definition") if airbyte == "owned-source" else "ab_list_sources() { return 1; }"
    stubs = namespace_answer(0, "") + listing + LOGGED_ERRORS

    code, calls, stderr = run_tick(f"printf '%b\\n' '{NO_SECRET_PLAN}'", tmp_path, stubs)

    assert (code, calls) == (2, []), stderr
    assert SECRETS_NAMESPACE in logged_namespaces(stderr), stderr
    owned = [
        json.loads(line.split(" ", 2)[1])["owned_sources"] for line in stderr.splitlines() if line.startswith("ERROR {")
    ]
    assert owned == [["alpha-definition-0"] if airbyte == "owned-source" else None], stderr


@pytest.mark.parametrize(
    ("definitions", "args", "call"),
    [
        ((), '"" ""', "RECONCILE alpha"),
        (("marketplace-definition",), '"" ""', "RECONCILE alpha"),
        (("alpha-definition",), '"alpha" "main"', "REMOVE alpha main"),
    ],
    ids=["no-source", "foreign-source", "instance-run"],
)
def test_a_run_without_any_connector_secret_goes_on_when_it_cannot_remove_a_source_by_mistake(
    tmp_path: Path, definitions: tuple[str, ...], args: str, call: str
) -> None:
    removal = """reconcile_remove_instance() { printf 'REMOVE %s %s\\n' "$2" "$3" >> "$CALLS"; }"""
    stubs = namespace_answer(0, "") + airbyte_sources(*definitions) + removal

    code, calls, stderr = run_tick(f"printf '%b\\n' '{NO_SECRET_PLAN}'", tmp_path, stubs, args)

    assert code == 0, stderr
    assert call in calls
