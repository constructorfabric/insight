"""The record of removed connector instances, and the rebuild that hides their data.

CLI:
  connector_removals.py record --connector C --source-id S --tenant T
      Records the removal of the instance. A second record of it changes nothing.
  connector_removals.py forget --connector C --source-id S --tenant T
      Takes the record back, because the instance is configured again.
  connector_removals.py rebuild
      stdin:  the rebuild Workflows, as `kubectl get workflows -o json` prints them
      stdout: nothing when no removal waits for a rebuild. Else line 1
              `<level><TAB><message>`, and line 2, when a rebuild must start, the
              manifest of its Workflow

Spec: docs/components/backend/connectors/specs/management/SPEC.md section 7.2.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
from collections.abc import Collection
from datetime import UTC, datetime, timedelta
from enum import Enum
from typing import NamedTuple

from pydantic import AwareDatetime, BaseModel, ConfigDict, TypeAdapter, ValidationError
from sweep.ledger import Ledger, LedgerError, _quote
from sweep.plan import Instance

TABLE = "ingestion_history.connector_removals"

COMPONENT = "connector-removal-rebuild"
REMOVALS_ANNOTATION = "insight.cyberfabric.com/removals"

#: INVARIANT: one run names its removals in an annotation, and Kubernetes refuses
#: an object with more than 256 KiB of them.
MAX_REMOVALS_PER_RUN = 500
RETRY_AFTER_FAILURE = timedelta(hours=1)


class Removal(NamedTuple):
    insight_tenant_id: str
    connector: str
    source_id: str
    version: int


class Phase(Enum):
    UNFINISHED = "unfinished"
    SUCCEEDED = "succeeded"
    FAILED = "failed"


class Run(NamedTuple):
    phase: Phase
    finished_at: datetime | None
    removals: frozenset[Removal]


class Step(Enum):
    NOTHING = "nothing"
    WAIT_FOR_RUN = "wait_for_run"
    WAIT_AFTER_FAILURE = "wait_after_failure"
    SUBMIT = "submit"


class Plan(NamedTuple):
    rebuilt: frozenset[Removal]
    pending: frozenset[Removal]
    step: Step


class _Metadata(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    annotations: dict[str, str] = {}


class _Status(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    phase: str = ""
    finishedAt: AwareDatetime | None = None


class _Workflow(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    metadata: _Metadata
    status: _Status = _Status()


class _WorkflowList(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    items: tuple[_Workflow, ...]


_REMOVALS = TypeAdapter(tuple[Removal, ...])
_PHASES = {"Succeeded": Phase.SUCCEEDED, "Failed": Phase.FAILED, "Error": Phase.FAILED}


def plan(pending: Collection[Removal], runs: Collection[Run], now: datetime) -> Plan:
    covered = frozenset(removal for run in runs if run.phase is Phase.SUCCEEDED for removal in run.removals)
    rebuilt = covered.intersection(pending)
    left = frozenset(pending) - rebuilt

    if not left:
        step = Step.NOTHING
    elif any(run.phase is Phase.UNFINISHED for run in runs):
        step = Step.WAIT_FOR_RUN
    elif any(
        run.phase is Phase.FAILED and run.finished_at is not None and now - run.finished_at < RETRY_AFTER_FAILURE
        for run in runs
    ):
        step = Step.WAIT_AFTER_FAILURE
    else:
        step = Step.SUBMIT
    return Plan(rebuilt, left, step)


def runs_of(listing: str) -> list[Run]:
    return [
        Run(
            _PHASES.get(workflow.status.phase, Phase.UNFINISHED),
            workflow.status.finishedAt,
            frozenset(_REMOVALS.validate_json(workflow.metadata.annotations.get(REMOVALS_ANNOTATION, "[]"))),
        )
        for workflow in _WorkflowList.model_validate_json(listing).items
    ]


def manifest(removals: Collection[Removal], namespace: str, controller_instance_id: str) -> dict[str, object]:
    connectors = sorted({removal.connector for removal in removals})
    labels = {"app.kubernetes.io/name": "insight-reconcile", "app.kubernetes.io/component": COMPONENT}
    if controller_instance_id:
        labels["workflows.argoproj.io/controller-instanceid"] = controller_instance_id
    parameters = {
        "dbt_select": " ".join(f"tag:{connector}+" for connector in connectors),
        "dbt_exclude": " ".join([*(f"tag:{connector}" for connector in connectors), "identity_inputs"]),
    }
    return {
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Workflow",
        "metadata": {
            "generateName": f"{COMPONENT}-",
            "namespace": namespace,
            "labels": labels,
            "annotations": {REMOVALS_ANNOTATION: json.dumps(sorted(removals))},
        },
        "spec": {
            "workflowTemplateRef": {"name": COMPONENT},
            "arguments": {"parameters": [{"name": name, "value": value} for name, value in parameters.items()]},
        },
    }


class RemovalLedger(Ledger):
    """INVARIANT: each write is one `INSERT ... SELECT` of the next `_version`, so a repeat inserts no row."""

    def record(self, instance: Instance) -> None:
        self._post(
            (
                f"INSERT INTO {TABLE} "
                f"SELECT {_quote(instance.tenant_id)}, {_quote(instance.connector)}, {_quote(instance.source_id)}, "
                f"true, now64(3), NULL, max(_version) + 1 FROM {TABLE} "
                f"WHERE {_is(instance)} HAVING NOT argMax(removed, _version)"
            ).encode()
        )

    def forget(self, instance: Instance) -> None:
        self._post(
            (
                f"INSERT INTO {TABLE} "
                "SELECT insight_tenant_id, connector, source_id, false, removed_at, rebuilt_at, _version + 1 "
                f"FROM {TABLE} FINAL WHERE {_is(instance)} AND removed"
            ).encode()
        )

    def not_rebuilt(self) -> list[Removal]:
        rows = self._select(
            f"SELECT insight_tenant_id, connector, source_id, _version AS version FROM {TABLE} FINAL "
            f"WHERE removed AND rebuilt_at IS NULL ORDER BY removed_at LIMIT {MAX_REMOVALS_PER_RUN}"
        )
        return [
            Removal(row["insight_tenant_id"], row["connector"], row["source_id"], int(row["version"])) for row in rows
        ]

    def mark_rebuilt(self, removals: Collection[Removal]) -> None:
        if not removals:
            return
        keys = ", ".join(
            f"({_quote(removal.insight_tenant_id)}, {_quote(removal.connector)}, "
            f"{_quote(removal.source_id)}, {removal.version})"
            for removal in sorted(removals)
        )
        self._post(
            (
                f"INSERT INTO {TABLE} "
                "SELECT insight_tenant_id, connector, source_id, removed, removed_at, now64(3), _version + 1 "
                f"FROM {TABLE} FINAL WHERE (insight_tenant_id, connector, source_id, _version) IN ({keys})"
            ).encode()
        )


def _is(instance: Instance) -> str:
    return (
        f"insight_tenant_id = {_quote(instance.tenant_id)} "
        f"AND connector = {_quote(instance.connector)} AND source_id = {_quote(instance.source_id)}"
    )


def rebuild(ledger: RemovalLedger, listing: str, now: datetime) -> list[str]:
    planned = plan(ledger.not_rebuilt(), runs_of(listing), now)
    ledger.mark_rebuilt(planned.rebuilt)

    connectors = ", ".join(sorted({removal.connector for removal in planned.pending}))
    match planned.step:
        case Step.NOTHING:
            return []
        case Step.WAIT_FOR_RUN:
            return [f"INFO\tA rebuild runs. The next one takes the data of {connectors} out of analytics."]
        case Step.WAIT_AFTER_FAILURE:
            return [f"ERROR\tThe last rebuild failed, and analytics still counts the data of {connectors}."]
        case Step.SUBMIT:
            workflow = manifest(
                planned.pending, os.environ["INSIGHT_NAMESPACE"], os.environ.get("ARGO_INSTANCE_ID", "")
            )
            return [f"CHANGE\tA rebuild takes the data of {connectors} out of analytics.", json.dumps(workflow)]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    for command in ("record", "forget"):
        write = commands.add_parser(command)
        for name in ("--connector", "--source-id", "--tenant"):
            write.add_argument(name, required=True)
    commands.add_parser("rebuild")
    args = parser.parse_args(argv)

    try:
        ledger = RemovalLedger.from_env()
        match args.command:
            case "record":
                ledger.record(Instance(args.connector, args.tenant, args.source_id))
            case "forget":
                ledger.forget(Instance(args.connector, args.tenant, args.source_id))
            case "rebuild":
                print("\n".join(rebuild(ledger, sys.stdin.read(), datetime.now(UTC))))
    except LedgerError as error:
        print(error, file=sys.stderr)
        return 1
    except ValidationError as error:
        fields = ", ".join(f"{'.'.join(map(str, e['loc']))} ({e['type']})" for e in error.errors(include_input=False))
        print(f"The Workflow listing has fields of the wrong type: {fields}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
