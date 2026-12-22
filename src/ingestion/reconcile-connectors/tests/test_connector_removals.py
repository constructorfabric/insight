"""The record of removed connector instances, and the one rebuild that hides their data.

The tests of the record need a ClickHouse server: see `test_sweep_against_clickhouse.py`
for `SWEEP_TEST_CH_URL`. They truncate `ingestion_history.connector_removals`.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from datetime import UTC, datetime, timedelta
from pathlib import Path
from urllib.parse import urlsplit

import pytest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "python"))
sys.path.insert(0, str(ROOT.parent / "dbt" / "tests"))

from connector_removals import (
    COMPONENT,
    REMOVALS_ANNOTATION,
    Phase,
    Plan,
    Removal,
    RemovalLedger,
    Run,
    Step,
    manifest,
    plan,
    runs_of,
)
from removals import create_removals
from sweep.plan import Instance

TENANT = "11111111-1111-4111-8111-111111111111"
NOW = datetime(2026, 1, 1, 12, tzinfo=UTC)
JIRA = Removal(TENANT, "jira", "jira-0123456789ab", 1)
ZOOM = Removal(TENANT, "zoom", "zoom-0123456789ab", 1)


def run(phase: Phase, *removals: Removal, ago: timedelta = timedelta(minutes=5)) -> Run:
    return Run(phase, None if phase is Phase.UNFINISHED else NOW - ago, frozenset(removals))


@pytest.mark.parametrize(
    ("pending", "runs", "rebuilt", "step"),
    [
        ([], [], [], Step.NOTHING),
        ([JIRA, ZOOM], [], [], Step.SUBMIT),
        ([JIRA], [run(Phase.UNFINISHED, JIRA)], [], Step.WAIT_FOR_RUN),
        ([ZOOM], [run(Phase.UNFINISHED, JIRA)], [], Step.WAIT_FOR_RUN),
        ([JIRA], [run(Phase.SUCCEEDED, JIRA)], [JIRA], Step.NOTHING),
        ([JIRA, ZOOM], [run(Phase.SUCCEEDED, JIRA)], [JIRA], Step.SUBMIT),
        ([JIRA._replace(version=3)], [run(Phase.SUCCEEDED, JIRA)], [], Step.SUBMIT),
        ([JIRA], [run(Phase.FAILED, JIRA)], [], Step.WAIT_AFTER_FAILURE),
        ([JIRA], [run(Phase.FAILED, JIRA, ago=timedelta(hours=2))], [], Step.SUBMIT),
    ],
    ids=[
        "no-removal",
        "one-run-for-all",
        "its-run-is-not-finished",
        "the-run-of-another-is-not-finished",
        "its-run-succeeded",
        "a-later-removal-waits-for-its-own-run",
        "removed-again-after-its-run",
        "its-run-failed-now",
        "its-run-failed-long-ago",
    ],
)
def test_at_most_one_rebuild_runs_and_it_takes_every_removal_that_waits(
    pending: list[Removal], runs: list[Run], rebuilt: list[Removal], step: Step
) -> None:
    assert plan(pending, runs, NOW) == Plan(frozenset(rebuilt), frozenset(pending) - frozenset(rebuilt), step)


def test_a_run_reads_back_the_removals_it_was_submitted_with() -> None:
    submitted = manifest([ZOOM, JIRA], "example", "")
    listing = json.dumps(
        {"items": [{**submitted, "status": {"phase": "Succeeded", "finishedAt": "2026-01-01T11:55:00Z"}}]}
    )

    assert runs_of(listing) == [run(Phase.SUCCEEDED, JIRA, ZOOM)]


def test_a_run_rebuilds_what_is_downstream_of_its_connectors_and_not_their_staging() -> None:
    again = JIRA._replace(source_id="jira-ba9876543210")
    submitted = manifest([ZOOM, JIRA, again], "example", "example-argo")

    assert submitted["spec"] == {
        "workflowTemplateRef": {"name": "connector-removal-rebuild"},
        "arguments": {
            "parameters": [
                {"name": "dbt_select", "value": "tag:jira+ tag:zoom+"},
                {"name": "dbt_exclude", "value": "tag:jira tag:zoom identity_inputs"},
            ]
        },
    }
    labels = submitted["metadata"]["labels"]
    assert labels["app.kubernetes.io/component"] == COMPONENT
    assert labels["workflows.argoproj.io/controller-instanceid"] == "example-argo"


KUBECTL = """#!/usr/bin/env bash
case "$*" in
  *' get workflows.argoproj.io -l app.kubernetes.io/component=connector-removal-rebuild -o json') cat "$WORKFLOWS" ;;
  'create -f -') cat > "$CREATED"; exit "$CREATE_RC" ;;
  *) printf 'unexpected kubectl %s\\n' "$*" >&2; exit 1 ;;
esac
"""


@pytest.mark.parametrize(
    ("answer", "arguments", "create_rc", "status", "created", "message"),
    [
        ("CHANGE\\tstarts\\n{}", "0", "0", 0, True, "CHANGE starts"),
        ("CHANGE\\tstarts\\n{}", "0", "1", 1, True, "ERROR The create of the rebuild Workflow failed"),
        ("CHANGE\\tstarts\\n{}", "1", "0", 0, False, "INFO The rebuild for removed connectors is skipped"),
        ("INFO\\ta rebuild runs", "0", "0", 0, False, "INFO a rebuild runs"),
        ("ERROR\\tthe last one failed", "0", "0", 1, False, "ERROR the last one failed"),
        ("", "0", "0", 0, False, ""),
    ],
    ids=["submit", "refused-create", "no-sync-trigger", "wait", "failed-run", "nothing"],
)
def test_the_rebuild_step_submits_only_what_the_plan_says(
    tmp_path: Path, answer: str, arguments: str, create_rc: str, status: int, created: bool, message: str
) -> None:
    kubectl = tmp_path / "kubectl"
    kubectl.write_text(KUBECTL, encoding="utf-8")
    kubectl.chmod(0o755)
    workflows = tmp_path / "workflows.json"
    workflows.write_text('{"items": []}', encoding="utf-8")
    script = f"""
    source "{ROOT}/lib/removals.sh"
    log_line() {{ printf '%s\\n' "$*"; }}
    reconcile_with_object_lock() {{ shift; "$@"; }}
    python3() {{ cat >/dev/null; printf '{answer}'; }}
    removals_rebuild {arguments}
    """
    env = {
        **os.environ,
        "PATH": f"{tmp_path}{os.pathsep}{os.environ['PATH']}",
        "INSIGHT_NAMESPACE": "example",
        "WORKFLOWS": str(workflows),
        "CREATED": str(tmp_path / "created"),
        "CREATE_RC": create_rc,
    }

    result = subprocess.run(["bash", "-c", script], env=env, capture_output=True, text=True, check=False)

    assert result.returncode == status, result.stderr
    assert (tmp_path / "created").exists() == created
    assert message in result.stdout


CH_URL = os.environ.get("SWEEP_TEST_CH_URL")
CH_USER = os.environ.get("SWEEP_TEST_CH_USER", "default")
CH_PASSWORD = os.environ.get("SWEEP_TEST_CH_PASSWORD")
needs_clickhouse = pytest.mark.skipif(not (CH_URL and CH_PASSWORD), reason="SWEEP_TEST_CH_URL is not set")


@pytest.fixture
def ledger() -> RemovalLedger:
    ledger = RemovalLedger(str(CH_URL), CH_USER, str(CH_PASSWORD))
    create_removals(lambda statement: ledger._post(statement.encode()))
    ledger._post(b"TRUNCATE TABLE ingestion_history.connector_removals")
    return ledger


def removed(ledger: RemovalLedger) -> list[tuple[str, str]]:
    rows = ledger._select(
        "SELECT connector, source_id FROM ingestion_history.connector_removals FINAL WHERE removed ORDER BY ALL"
    )
    return [(row["connector"], row["source_id"]) for row in rows]


@needs_clickhouse
def test_a_repeated_record_and_a_repeated_forget_write_no_row(ledger: RemovalLedger) -> None:
    instance = Instance("jira", TENANT, "it's")
    versions = []
    for write in (ledger.record, ledger.record, ledger.forget, ledger.forget, ledger.record):
        write(instance)
        (row,) = ledger._select("SELECT toUInt32(count()) AS rows FROM ingestion_history.connector_removals")
        versions.append((removed(ledger), row["rows"]))

    present, absent = [("jira", "it's")], []
    assert versions == [(present, 1), (present, 1), (absent, 2), (absent, 2), (present, 3)]


@needs_clickhouse
def test_a_forget_touches_no_other_instance(ledger: RemovalLedger) -> None:
    other_tenant = "22222222-2222-4222-8222-222222222222"
    ledger.record(Instance("jira", TENANT, "main"))
    ledger.record(Instance("jira", TENANT, "second"))
    ledger.record(Instance("zoom", TENANT, "main"))
    ledger.record(Instance("jira", other_tenant, "main"))

    ledger.forget(Instance("jira", TENANT, "main"))

    assert removed(ledger) == [("jira", "main"), ("jira", "second"), ("zoom", "main")]


@needs_clickhouse
def test_a_removal_waits_for_a_rebuild_until_a_run_took_that_removal(ledger: RemovalLedger) -> None:
    instance = Instance("jira", TENANT, "main")
    ledger.record(instance)
    first = ledger.not_rebuilt()

    ledger.forget(instance)
    assert ledger.not_rebuilt() == []
    ledger.record(instance)
    ledger.mark_rebuilt(first)
    second = ledger.not_rebuilt()
    assert [removal.version for removal in second] == [3], "the run took the removal before this one"

    ledger.mark_rebuilt(second)
    assert ledger.not_rebuilt() == []
    assert removed(ledger) == [("jira", "main")]


@needs_clickhouse
def test_the_rebuild_command_marks_a_finished_run_and_plans_the_next(ledger: RemovalLedger) -> None:
    ledger.record(Instance("jira", TENANT, "main"))
    done = manifest(ledger.not_rebuilt(), "example", "")
    ledger.record(Instance("zoom", TENANT, "main"))
    listing = {"items": [{**done, "status": {"phase": "Succeeded", "finishedAt": "2026-01-01T00:00:00Z"}}]}
    server = urlsplit(str(CH_URL))

    result = subprocess.run(
        [sys.executable, str(ROOT / "python/connector_removals.py"), "rebuild"],
        input=json.dumps(listing),
        env={
            **os.environ,
            "RECONCILE_DEST_CLICKHOUSE_HOST": str(server.hostname),
            "RECONCILE_DEST_CLICKHOUSE_PORT": str(server.port),
            "RECONCILE_SWEEP_CLICKHOUSE_USERNAME": CH_USER,
            "RECONCILE_SWEEP_CLICKHOUSE_PASSWORD": str(CH_PASSWORD),
            "INSIGHT_NAMESPACE": "example",
        },
        capture_output=True,
        text=True,
        check=False,
    )

    assert result.returncode == 0, result.stderr
    message, workflow = result.stdout.splitlines()
    assert message == "CHANGE\tA rebuild takes the data of zoom out of analytics."
    assert [
        name for _, name, _, _ in json.loads(json.loads(workflow)["metadata"]["annotations"][REMOVALS_ANNOTATION])
    ] == ["zoom"]
    assert [removal.connector for removal in ledger.not_rebuilt()] == ["zoom"]
