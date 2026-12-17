"""The result of one reconcile run for one instance (management SPEC section 7.1).

CLI:
  instance_result.py verdict [--timed-out] --config-file PATH --spec-file PATH
      stdin: the HTTP 200 answer of `POST /api/v1/scheduler/sources/check_connection`
      --spec-file: the answer of `POST /api/v1/source_definition_specifications/get`.
      stdout: `passed`, or `failed<TAB><reason>`
  instance_result.py record --connector C --source-id S --tenant T --revision R --outcome O
      stdin: the reason of a failed check
      Writes one result row to the connector health ledger.
"""

from __future__ import annotations

import argparse
import json
import sys
from enum import StrEnum
from pathlib import Path
from typing import Literal, NamedTuple

from pydantic import BaseModel, ConfigDict, JsonValue, ValidationError
from secret_pieces import holds_a_secret
from sweep import plan
from sweep.ledger import Ledger, LedgerError


class Outcome(StrEnum):
    CONFIGURED = "configured"
    CHECK_FAILED = "check_failed"
    PROVISIONING_FAILED = "provisioning_failed"


EVENTS = {
    Outcome.CONFIGURED: plan.CONNECTOR_CONFIGURED,
    Outcome.CHECK_FAILED: plan.CONNECTOR_CHECK_FAILED,
    Outcome.PROVISIONING_FAILED: plan.CONNECTOR_CHECK_FAILED,
}

CHECK_DID_NOT_FINISH = "The connection check did not finish."
CHECK_FAILED = "The connection check failed."
PROVISIONING_FAILED = (
    "The connection check passed, but the connector could not be set up. Insight tries again within 15 minutes."
)

REASON_MAX_CHARS = 1000
INSTANCE_ID_FIELDS = frozenset({"insight_tenant_id", "insight_source_id"})


class JobInfo(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    succeeded: bool


class CheckAnswer(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    status: Literal["succeeded", "failed"]
    message: str | None = None
    jobInfo: JobInfo | None = None


class DefinitionSpec(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    connectionSpecification: dict[str, JsonValue]


class Verdict(NamedTuple):
    passed: bool
    reason: str


class Failure(NamedTuple):
    fixed_reason: str
    airbyte_message: str


def plain_keys(spec_answer: str) -> frozenset[str]:
    try:
        schema = DefinitionSpec.model_validate_json(spec_answer).connectionSpecification
    except ValidationError:
        return frozenset()
    listed: set[str] = set()
    secret: set[str] = set()
    pending: list[JsonValue] = [schema]
    while pending:
        node = pending.pop()
        if isinstance(node, dict):
            fields = node.get("properties")
            if isinstance(fields, dict):
                for key, field in fields.items():
                    marked = isinstance(field, dict) and field.get("airbyte_secret") is True
                    (secret if marked else listed).add(key)
            pending.extend(node.values())
        elif isinstance(node, list):
            pending.extend(node)
    if not secret:
        return frozenset()
    return frozenset(listed - secret)


def _secret_values(config: JsonValue, plain: frozenset[str]) -> set[str]:
    values: set[str] = set()
    pending: list[tuple[JsonValue, bool]] = [(config, False)]
    while pending:
        value, secret = pending.pop()
        if isinstance(value, dict):
            pending.extend(
                (item, secret or key not in plain) for key, item in value.items() if key not in INSTANCE_ID_FIELDS
            )
        elif isinstance(value, list):
            pending.extend((item, secret) for item in value)
        elif secret and isinstance(value, str):
            values.add(value)
            try:
                pending.append((json.loads(value), True))
            except (ValueError, RecursionError):
                pass
        elif secret and isinstance(value, int | float) and not isinstance(value, bool):
            values.add(json.dumps(value))
    return values


def _failure(timed_out: bool, body: str) -> Failure | None:
    if timed_out:
        return Failure(CHECK_DID_NOT_FINISH, "")
    try:
        answer = CheckAnswer.model_validate_json(body)
    except ValidationError:
        return Failure(CHECK_FAILED, "")
    if answer.status == "succeeded":
        return None
    if answer.jobInfo is not None and not answer.jobInfo.succeeded:
        return Failure(CHECK_FAILED, "")
    return Failure(CHECK_FAILED, answer.message or "")


def verdict(timed_out: bool, body: str, config: JsonValue, plain: frozenset[str] = frozenset()) -> Verdict:
    """The verdict reads `status`. When the check job did not run, the message is not the connector's."""
    failure = _failure(timed_out, body)
    if failure is None:
        return Verdict(True, "")
    # INVARIANT: the text checked is the text stored. The shell drops each NUL,
    # and the record drops the outer whitespace.
    message = failure.airbyte_message.replace("\0", "").strip()
    if not message:
        return Verdict(False, failure.fixed_reason)
    if holds_a_secret(message, _secret_values(config, plain)):
        return Verdict(False, CHECK_FAILED)
    return Verdict(False, message[:REASON_MAX_CHARS])


def record(instance: plan.Instance, revision: str, outcome: Outcome, reason: str) -> None:
    if outcome is Outcome.CONFIGURED:
        reason = ""
    elif outcome is Outcome.PROVISIONING_FAILED:
        reason = PROVISIONING_FAILED
    Ledger.from_env().insert([plan.plan_result(instance, EVENTS[outcome], revision, reason)])


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    check = commands.add_parser("verdict")
    check.add_argument("--timed-out", action="store_true")
    check.add_argument("--config-file", type=Path, required=True)
    check.add_argument("--spec-file", type=Path, required=True)
    result = commands.add_parser("record")
    for name in ("--connector", "--source-id", "--tenant", "--revision"):
        result.add_argument(name, required=True)
    result.add_argument("--outcome", type=Outcome, choices=list(Outcome), required=True)
    args = parser.parse_args(argv)

    if args.command == "verdict":
        config = json.loads(args.config_file.read_text(encoding="utf-8"))
        plain = plain_keys(args.spec_file.read_text(encoding="utf-8"))
        passed, reason = verdict(args.timed_out, sys.stdin.read(), config, plain)
        print("passed" if passed else f"failed\t{reason}")
        return 0

    instance = plan.Instance(args.connector, args.tenant, args.source_id)
    try:
        record(instance, args.revision, args.outcome, sys.stdin.read().strip())
    except LedgerError as error:
        print(f"The ledger refused the result of the run: {type(error).__name__}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
