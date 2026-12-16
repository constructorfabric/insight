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
import base64
import binascii
import json
import re
import sys
from enum import StrEnum
from pathlib import Path
from typing import Literal, NamedTuple
from urllib.parse import quote, quote_plus

from pydantic import BaseModel, ConfigDict, JsonValue, ValidationError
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

CHECK_DID_NOT_FINISH = "The check did not finish"
CHECK_FAILED = "The check failed."
CHECK_UNREADABLE = "The check answer is unreadable."
PROVISIONING_FAILED = "The check passed, but the provisioning of the connector failed."

REASON_MAX_CHARS = 1000
REDACTED = "***"
#: The fields that name the instance. Their values are no secrets.
IDENTITY_FIELDS = frozenset({"insight_tenant_id", "insight_source_id"})
BASE64_TOKEN = re.compile(r"[A-Za-z0-9+/_-]{8,}={0,2}")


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


def _values(config: JsonValue) -> set[str]:
    """Each string and number of the config, also inside a string that holds JSON."""
    values: set[str] = set()
    pending: list[JsonValue] = [config]
    while pending:
        value = pending.pop()
        if isinstance(value, dict):
            pending.extend(item for key, item in value.items() if key not in IDENTITY_FIELDS)
        elif isinstance(value, list):
            pending.extend(value)
        elif isinstance(value, str):
            values.add(value)
            try:
                pending.append(json.loads(value))
            except ValueError:
                pass
        elif isinstance(value, int | float) and not isinstance(value, bool):
            values.add(json.dumps(value))
    return {value for value in values if value.strip()}


def _forms(value: str) -> set[str]:
    """The spellings of a value that a message can carry, with whitespace collapsed."""
    forms = {
        value,
        json.dumps(value)[1:-1],
        json.dumps(value, ensure_ascii=False)[1:-1],
        quote(value),
        quote(value, safe=""),
        quote_plus(value),
    }
    return {" ".join(form.split()) for form in forms} - {""}


def _decoded(token: str) -> str:
    padded = token + "=" * (-len(token) % 4)
    for altchars in (b"+/", b"-_"):
        try:
            return base64.b64decode(padded, altchars=altchars, validate=True).decode("utf-8")
        except (binascii.Error, UnicodeDecodeError):
            continue
    return ""


def _spans(reason: str, values: set[str]) -> list[tuple[int, int]]:
    forms: set[str] = set()
    for value in values:
        forms |= _forms(value)
    spans = []
    for form in forms:
        start = reason.find(form)
        while start != -1:
            spans.append((start, start + len(form)))
            start = reason.find(form, start + 1)
    for token in BASE64_TOKEN.finditer(reason):
        decoded = _decoded(token.group())
        if decoded and any(value in decoded for value in values):
            spans.append(token.span())
    return spans


def _union(spans: list[tuple[int, int]]) -> list[tuple[int, int]]:
    union: list[tuple[int, int]] = []
    for start, stop in sorted(spans):
        if union and start <= union[-1][1]:
            union[-1] = (union[-1][0], max(union[-1][1], stop))
        else:
            union.append((start, stop))
    return union


def scrub(reason: str, config: JsonValue) -> str:
    """SAFETY: hides every spelling of every config value, before the cut."""
    reason = " ".join(reason.split())
    parts, end = [], 0
    for start, stop in _union(_spans(reason, _values(config))):
        parts += [reason[end:start], REDACTED]
        end = stop
    parts.append(reason[end:])
    return "".join(parts)[:REASON_MAX_CHARS]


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
