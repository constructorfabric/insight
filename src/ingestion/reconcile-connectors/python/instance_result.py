"""The result of one reconcile run for one instance (management SPEC section 7.1).

CLI:
  instance_result.py verdict --status CODE [--timed-out] --config-file PATH
      stdin: the answer of `POST /api/v1/scheduler/sources/check_connection`
      stdout: `passed`, or `failed<TAB><reason>` on one line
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
from sweep import plan
from sweep.ledger import Ledger, LedgerError


class Outcome(StrEnum):
    """How a run that holds the instance lock ends. Every outcome writes one result."""

    CONFIGURED = "configured"
    CHECK_FAILED = "check_failed"
    PROVISIONING_FAILED = "provisioning_failed"


EVENTS = {
    Outcome.CONFIGURED: plan.CONNECTOR_CONFIGURED,
    Outcome.CHECK_FAILED: plan.CONNECTOR_CHECK_FAILED,
    Outcome.PROVISIONING_FAILED: plan.CONNECTOR_CHECK_FAILED,
}

CHECK_DID_NOT_FINISH = "The check did not finish"
CHECK_FAILED = "The check failed."
CHECK_UNREADABLE = "The check answer is unreadable."
PROVISIONING_FAILED = "The check passed, but the provisioning of the connector failed."

REASON_MAX_CHARS = 1000
#: SAFETY: a config value this long or longer is removed from a reason. A
#: shorter one is a plain word more often than a credential, and the service
#: removes each secret field value of any length before it shows a reason.
SECRET_MIN_CHARS = 8
REDACTED = "***"


class CheckAnswer(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    status: Literal["succeeded", "failed"]
    message: str | None = None


class ErrorAnswer(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    message: str | None = None


class Verdict(NamedTuple):
    passed: bool
    reason: str


def _values(config: JsonValue) -> list[str]:
    if isinstance(config, str):
        return [config]
    if isinstance(config, dict):
        return [value for item in config.values() for value in _values(item)]
    if isinstance(config, list):
        return [value for item in config for value in _values(item)]
    return []


def scrub(reason: str, config: JsonValue) -> str:
    secrets = sorted({value for value in _values(config) if len(value) >= SECRET_MIN_CHARS}, key=len, reverse=True)
    for secret in secrets:
        reason = reason.replace(secret, REDACTED)
    return " ".join(reason.split())[:REASON_MAX_CHARS]


def _failure(http_status: int, timed_out: bool, body: str) -> str | None:
    if timed_out:
        return CHECK_DID_NOT_FINISH
    if http_status != 200:
        try:
            message = ErrorAnswer.model_validate_json(body).message
        except ValidationError:
            message = None
        return message or f"The check did not run: Airbyte answered HTTP {http_status}."
    try:
        answer = CheckAnswer.model_validate_json(body)
    except ValidationError:
        return CHECK_UNREADABLE
    if answer.status == "succeeded":
        return None
    return answer.message or CHECK_FAILED


def verdict(http_status: int, timed_out: bool, body: str, config: JsonValue) -> Verdict:
    """The verdict reads `status`. `jobInfo.succeeded` only says that the check job ran."""
    reason = _failure(http_status, timed_out, body)
    if reason is None:
        return Verdict(True, "")
    return Verdict(False, scrub(reason, config) or CHECK_FAILED)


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
    check.add_argument("--status", type=int, required=True)
    check.add_argument("--timed-out", action="store_true")
    check.add_argument("--config-file", type=Path, required=True)
    result = commands.add_parser("record")
    for name in ("--connector", "--source-id", "--tenant", "--revision"):
        result.add_argument(name, required=True)
    result.add_argument("--outcome", type=Outcome, choices=list(Outcome), required=True)
    args = parser.parse_args(argv)

    if args.command == "verdict":
        config = json.loads(args.config_file.read_text(encoding="utf-8"))
        passed, reason = verdict(args.status, args.timed_out, sys.stdin.read(), config)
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
