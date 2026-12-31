from __future__ import annotations

import re
from typing import TYPE_CHECKING

from jsonschema import Draft7Validator, FormatChecker, SchemaError

if TYPE_CHECKING:
    from collections.abc import Iterator, Set

    from pydantic import JsonValue

NESTED_WORDS = ("if", "then", "else", "not")
LIST_WORDS = ("anyOf", "allOf", "oneOf")
# INVARIANT: each word means the same in draft-07, in draft 2020-12, in the CDK and in the connectors service.
WORDS = frozenset(
    {
        *NESTED_WORDS,
        *LIST_WORDS,
        "properties",
        "required",
        "type",
        "const",
        "enum",
        "minimum",
        "maximum",
        "minLength",
        "maxLength",
        "minItems",
        "maxItems",
        "pattern",
    }
)

ESCAPED = r"\\[.^$*+?()\[\]{}|/\\-]"
CHARACTER_CLASS = rf"\[\^?(?:{ESCAPED}|[A-Za-z0-9](?:-[A-Za-z0-9])?|[^\\\[\]&~^A-Za-z0-9-])+\]"
REPEAT = r"(?:(?:[*+?]|\{[0-9]{1,3}(?:,[0-9]{0,3})?\})\??)?"
# INVARIANT: Python `re` and the Rust crate `regex` match the same text with a pattern of this form.
PORTABLE_PATTERN = re.compile(
    rf"(?:(?:{ESCAPED}|{CHARACTER_CLASS}|\)|[^\\\[\](){{}}*+?|^$]){REPEAT}|\((?:\?:|(?!\?))|[|^$])*"
)
LITERAL = re.compile(rf"{ESCAPED}|{CHARACTER_CLASS}")


def _schemas(schema: JsonValue, field: str | None = None) -> Iterator[tuple[str | None, dict[str, JsonValue]]]:
    if not isinstance(schema, dict):
        return
    yield field, schema
    for word in NESTED_WORDS:
        yield from _schemas(schema.get(word), field)
    for word in LIST_WORDS:
        for branch in schema.get(word, ()):
            yield from _schemas(branch, field)
    for name, child in schema.get("properties", {}).items():
        yield from _schemas(child, name)


def _pattern_problem(field: str | None, pattern: str, network: Set[str]) -> str | None:
    if not PORTABLE_PATTERN.fullmatch(pattern):
        return f"has the pattern {pattern}, which Python and Rust can read differently or repeats more than 999 times"
    try:
        re.compile(pattern)
    except re.error as error:
        return f"has the pattern {pattern}, which does not compile: {error}"
    # INVARIANT: a network field holds no line break. Python also matches `$` before a last line break.
    if "$" in LITERAL.sub("", pattern) and field not in network:
        return f"has $ in the pattern {pattern}. Only the pattern of a field in egress_fields can have it"
    return None


def _schema_error(rule: dict[str, JsonValue]) -> str | None:
    try:
        # INVARIANT: draft-07 and draft 2020-12 define each word of `WORDS` in the same way.
        Draft7Validator.check_schema(rule, format_checker=FormatChecker(formats=()))
    except SchemaError as error:
        return f"{error.json_path}: {error.message}"
    return None


def rule_problem(rule: dict[str, JsonValue], plain: Set[str], network: Set[str]) -> str | None:
    if not rule:
        return "has no schema word, so it checks nothing"
    invalid = _schema_error(rule)
    if invalid:
        return f"is not a valid JSON Schema: {invalid}"
    schemas = list(_schemas(rule))

    words = sorted({word for _, schema in schemas for word in schema} - WORDS)
    if words:
        return f"uses {', '.join(words)}. A rule can use only {', '.join(sorted(WORDS))}"

    required = {name for _, schema in schemas for name in schema.get("required", ())}
    named = {name for _, schema in schemas for name in schema.get("properties", {})}
    unseen = sorted((required | named) - plain)
    if unseen:
        return f"names {', '.join(unseen)}. A rule can name only the fields of the form that are not secret"

    patterns = ((field, schema["pattern"]) for field, schema in schemas if "pattern" in schema)
    problems = (_pattern_problem(field, pattern, network) for field, pattern in patterns)
    return next((problem for problem in problems if problem), None)
