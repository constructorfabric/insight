"""The result of one reconcile run for one instance (management SPEC section 7.1).

CLI:
  instance_result.py verdict --status CODE [--timed-out] --config-file PATH --spec-file PATH
      stdin: the answer of `POST /api/v1/scheduler/sources/check_connection`
      --spec-file: the answer of `POST /api/v1/source_definition_specifications/get`.
        The reason shows only the values of the fields it lists without an `airbyte_secret` mark.
        When the spec is unreadable or marks no field, the reason hides every config value.
      stdout: `passed`, or `failed<TAB><reason>` on one line
  instance_result.py record --connector C --source-id S --tenant T --revision R --outcome O
      stdin: the reason of a failed check
      Writes one result row to the connector health ledger.
"""

from __future__ import annotations

import argparse
import base64
import binascii
import html
import json
import re
import sys
from collections.abc import Iterator
from enum import StrEnum
from pathlib import Path
from typing import Literal, NamedTuple
from urllib.parse import unquote, unquote_plus

from destination_write_error import secret_pattern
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
CREDENTIAL_IN_MESSAGE = "The check failed. The message from Airbyte held a credential and is not shown."
PROVISIONING_FAILED = "The check passed, but the provisioning of the connector failed."

REASON_MAX_CHARS = 1000
REDACTED = "***"
INSTANCE_ID_FIELDS = frozenset({"insight_tenant_id", "insight_source_id"})
# SAFETY: a shorter value is not masked. It occurs by chance in any message, and
# 95**3 tries guess three printable characters.
MIN_SECRET_CHARS = 4
DECODE_ROUNDS = 3
BASE64_TOKEN = re.compile(r"[A-Za-z0-9+/_-]{8,}={0,2}")
ENCODED_TOKEN = re.compile(r"[A-Za-z0-9+/_-]{6,}")
HEX_RUN = re.compile(r"[0-9A-Fa-f]{8,}")
ESCAPE = re.compile(r"\\(?:u([0-9A-Fa-f]{4})|U([0-9A-Fa-f]{8})|x([0-9A-Fa-f]{2})|(.))", re.DOTALL)
ESCAPED_CHARS = {"n": "\n", "r": "\r", "t": "\t", "b": "\b", "f": "\f"}
URLSAFE_ALPHABET = str.maketrans("-_", "+/")
SCHEMA_BRANCHES = ("items", "oneOf", "anyOf", "allOf")


class CheckAnswer(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    status: Literal["succeeded", "failed"]
    message: str | None = None


class ErrorAnswer(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    message: str | None = None


class DefinitionSpec(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    connectionSpecification: dict[str, JsonValue]


class Verdict(NamedTuple):
    passed: bool
    reason: str


class Failure(NamedTuple):
    fixed_reason: str
    airbyte_message: str


def _marked_secret(field: JsonValue) -> bool:
    pending = [field]
    while pending:
        node = pending.pop()
        if isinstance(node, list):
            pending.extend(node)
        elif isinstance(node, dict):
            if "airbyte_secret" in node:
                return True
            pending.extend(node.get(branch) for branch in SCHEMA_BRANCHES)
    return False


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
                    (secret if _marked_secret(field) else listed).add(key)
            pending.extend(node.values())
        elif isinstance(node, list):
            pending.extend(node)
    return frozenset(listed - secret) if secret else frozenset()


def _secret_values(config: JsonValue, plain: frozenset[str]) -> set[str]:
    values: set[str] = set()
    pending: list[tuple[JsonValue, bool]] = [(config, False)]
    while pending:
        value, secret = pending.pop()
        if isinstance(value, dict):
            pending.extend(
                (item, secret or key not in plain)
                for key, item in value.items()
                if key not in INSTANCE_ID_FIELDS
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
    return {value for value in values if len(value.strip()) >= MIN_SECRET_CHARS}


def _collapsed(text: str) -> str:
    return " ".join(text.split())


def _decoded(token: str) -> str:
    padded = token + "=" * (-len(token) % 4)
    for altchars in (b"+/", b"-_"):
        try:
            return base64.b64decode(padded, altchars=altchars, validate=True).decode("utf-8")
        except (binascii.Error, UnicodeDecodeError):
            continue
    return ""


def _spans(reason: str, values: set[str]) -> list[tuple[int, int]]:
    forms = values | {_collapsed(value) for value in values}
    spelled = secret_pattern({form for form in forms if len(_collapsed(html.unescape(form))) <= len(reason)})
    each_start = re.compile(f"(?=({spelled.pattern}))", re.IGNORECASE)
    spans = [match.span(1) for match in each_start.finditer(reason)]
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


def _unescaped(text: str) -> str:
    def character(match: re.Match[str]) -> str:
        code = match.group(1) or match.group(2) or match.group(3)
        if code is None:
            return ESCAPED_CHARS.get(match.group(4), match.group(4))
        point = int(code, 16)
        return chr(point) if point <= sys.maxunicode else match.group(0)

    return ESCAPE.sub(character, text).encode("utf-16", "surrogatepass").decode("utf-16", "replace")


def _base64(piece: str) -> str:
    data = piece.translate(URLSAFE_ALPHABET)
    data = data[: len(data) - (len(data) % 4 == 1)]
    try:
        return base64.b64decode(data + "=" * (-len(data) % 4)).decode("utf-8", "replace")
    except binascii.Error:
        return ""


def _hex(run: str) -> str:
    return bytes.fromhex(run[: len(run) // 2 * 2]).decode("utf-8", "replace")


def _decoded_once(text: str) -> Iterator[str]:
    yield unquote(text)
    yield unquote_plus(text)
    yield html.unescape(text)
    yield _unescaped(text)
    for token in ENCODED_TOKEN.findall(text):
        for piece in {token, *re.split(r"[/-]", token)}:
            yield from (_base64(piece[offset:]) for offset in range(4))
    for run in HEX_RUN.findall(text):
        yield from (_hex(run[offset:]) for offset in range(2))


def _holds_a_value(text: str, values: set[str]) -> bool:
    forms = pending = {text}
    for _ in range(DECODE_ROUNDS):
        pending = {decoded for form in pending for decoded in _decoded_once(form)} - forms
        forms = forms | pending
    folded_forms = {_collapsed(form).casefold() for form in forms}
    folded_values = {_collapsed(value).casefold() for value in values}
    return any(value in form for form in folded_forms for value in folded_values)


def scrub(message: str, config: JsonValue, plain: frozenset[str]) -> str:
    message = _collapsed(message)
    values = _secret_values(config, plain)
    parts, end = [], 0
    for start, stop in _union(_spans(message, values)):
        parts += [message[end:start], REDACTED]
        end = stop
    parts.append(message[end:])
    masked = "".join(parts)
    if _holds_a_value(masked, values):
        return CREDENTIAL_IN_MESSAGE
    return masked[:REASON_MAX_CHARS]


def _failure(http_status: int, timed_out: bool, body: str) -> Failure | None:
    if timed_out:
        return Failure(CHECK_DID_NOT_FINISH, "")
    if http_status != 200:
        try:
            message = ErrorAnswer.model_validate_json(body).message
        except ValidationError:
            message = None
        return Failure(f"The check did not run: Airbyte answered HTTP {http_status}.", message or "")
    try:
        answer = CheckAnswer.model_validate_json(body)
    except ValidationError:
        return Failure(CHECK_UNREADABLE, "")
    if answer.status == "succeeded":
        return None
    return Failure(CHECK_FAILED, answer.message or "")


def verdict(
    http_status: int, timed_out: bool, body: str, config: JsonValue, plain: frozenset[str] = frozenset()
) -> Verdict:
    """The verdict reads `status`. `jobInfo.succeeded` only says that the check job ran."""
    failure = _failure(http_status, timed_out, body)
    if failure is None:
        return Verdict(True, "")
    return Verdict(False, scrub(failure.airbyte_message, config, plain) or failure.fixed_reason)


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
    check.add_argument("--spec-file", type=Path, required=True)
    result = commands.add_parser("record")
    for name in ("--connector", "--source-id", "--tenant", "--revision"):
        result.add_argument(name, required=True)
    result.add_argument("--outcome", type=Outcome, choices=list(Outcome), required=True)
    args = parser.parse_args(argv)

    if args.command == "verdict":
        config = json.loads(args.config_file.read_text(encoding="utf-8"))
        plain = plain_keys(args.spec_file.read_text(encoding="utf-8"))
        passed, reason = verdict(args.status, args.timed_out, sys.stdin.read(), config, plain)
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
