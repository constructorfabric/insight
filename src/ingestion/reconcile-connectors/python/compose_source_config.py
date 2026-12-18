#!/usr/bin/env python3
"""Compose an Airbyte source config from a K8s Secret's data plus platform fields.

CLI:
  compose_source_config.py --tenant-id T --source-id S [--injected-file PATH] [--spec-file PATH]

Stdin:  the Secret's decoded stringData object (extract_secret_data.py output).
Stdout: the source config as JSON, or the reason of exit 3.
Exit:   0 on success, 1 on JSON decode error, 3 when a Secret value does not
        have the type that the spec in --spec-file declares for its key.

A Secret value is a string. A string for a direct property of type `integer`,
`number` or `boolean` gets that type, unless the property also allows `string`.
An empty string for such a property is an absent value.

The Secret carries connector-specific credentials only. Identity
(`insight_tenant_id`, `insight_source_id`) and the fields in `--injected-file` are
platform-owned: they are added here so an operator never duplicates them into
the Secret payload.
"""

import argparse
import json
import math
import re
import sys
from pathlib import Path

from instance_result import DefinitionSpec
from pydantic import JsonValue, ValidationError

TENANT_FIELD = "insight_tenant_id"
SOURCE_FIELD = "insight_source_id"
PLATFORM_FIELDS = frozenset({TENANT_FIELD, SOURCE_FIELD})
WHOLE_NUMBER = re.compile(r"-?[0-9]+")
NUMBER = re.compile(r"-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?")
CONVERTED_TYPES = frozenset({"integer", "number", "boolean"})


class UntypedValue(ValueError):
    pass


def compose(secret_data: dict, tenant_id: str, source_id: str, injected: dict) -> dict:
    return {**secret_data, **injected, TENANT_FIELD: tenant_id, SOURCE_FIELD: source_id}


def _declared_types(field: JsonValue) -> frozenset[str]:
    declared = field.get("type") if isinstance(field, dict) else None
    if isinstance(declared, str):
        return frozenset({declared})
    if isinstance(declared, list):
        return frozenset(kind for kind in declared if isinstance(kind, str))
    return frozenset()


def _typed_value(key: str, value: JsonValue, types: frozenset[str]) -> JsonValue:
    if not isinstance(value, str) or not types or "string" in types:
        return value
    if "integer" in types:
        if WHOLE_NUMBER.fullmatch(value):
            try:
                return int(value)
            except ValueError:
                pass
        raise UntypedValue(f"The field {key} needs a whole number.")
    if "number" in types:
        if NUMBER.fullmatch(value):
            try:
                number = json.loads(value)
            except ValueError:
                number = None
            if number is not None and math.isfinite(number):
                return number
        raise UntypedValue(f"The field {key} needs a number.")
    if "boolean" in types:
        if value in ("true", "false"):
            return value == "true"
        raise UntypedValue(f"The field {key} needs true or false.")
    return value


def typed(secret_data: dict[str, JsonValue], spec_answer: str) -> dict[str, JsonValue]:
    try:
        fields = DefinitionSpec.model_validate_json(spec_answer).connectionSpecification.get("properties")
    except ValidationError:
        return secret_data
    if not isinstance(fields, dict):
        return secret_data
    converted: dict[str, JsonValue] = {}
    for key, value in secret_data.items():
        types = _declared_types(fields.get(key))
        if value == "" and types & CONVERTED_TYPES and "string" not in types:
            continue
        converted[key] = _typed_value(key, value, types)
    return converted


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--tenant-id", required=True)
    parser.add_argument("--source-id", required=True)
    parser.add_argument("--injected-file", type=Path)
    parser.add_argument("--spec-file", type=Path)
    args = parser.parse_args()

    try:
        secret_data = json.loads(sys.stdin.read().strip() or "{}") or {}
        injected_text = args.injected_file.read_text(encoding="utf-8") if args.injected_file else ""
        injected = json.loads(injected_text or "{}") or {}
    except json.JSONDecodeError as exc:
        print(f"compose_source_config: bad JSON: {exc}", file=sys.stderr)
        return 1

    if args.spec_file:
        try:
            secret_data = typed(secret_data, args.spec_file.read_text(encoding="utf-8"))
        except UntypedValue as error:
            print(error)
            return 3
    print(json.dumps(compose(secret_data, args.tenant_id, args.source_id, injected)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
