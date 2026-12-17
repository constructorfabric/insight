#!/usr/bin/env python3
"""Compose an Airbyte source config from a K8s Secret's data plus platform fields.

CLI:
  compose_source_config.py --tenant-id T --source-id S [--injected-file PATH]
                           [--connector-dir DIR]

Stdin:  the Secret's decoded stringData object (extract_secret_data.py output).
Stdout: the source config as JSON.
Exit:   0 on success, 1 on JSON decode error or an unreadable spec.

The Secret carries connector-specific credentials only. Identity
(`insight_tenant_id`, `insight_source_id`) and the fields in `--injected-file` are
platform-owned: they are added here so an operator never duplicates them into
the Secret payload.

A Secret holds text only. With `--connector-dir`, a value whose spec field has
the type integer, number or boolean reaches Airbyte as that type. Text that is
not a value of the type stays text.
"""

import argparse
import json
import math
import sys
from pathlib import Path

import yaml
from pydantic import BaseModel, ConfigDict, Field, JsonValue, ValidationError

TENANT_FIELD = "insight_tenant_id"
SOURCE_FIELD = "insight_source_id"
PLATFORM_FIELDS = frozenset({TENANT_FIELD, SOURCE_FIELD})


class _Model(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore", populate_by_name=True)


class _Property(_Model):
    type: str | list[str] | None = None

    def scalar_type(self) -> str | None:
        kinds = [self.type] if isinstance(self.type, str) else [kind for kind in self.type or [] if kind != "null"]
        return kinds[0] if len(kinds) == 1 else None


class _Spec(_Model):
    properties: dict[str, _Property] = {}


class _NocodeSpec(_Model):
    connection_specification: _Spec


class _Nocode(_Model):
    spec: _NocodeSpec


class _Cdk(_Model):
    connection_specification: _Spec = Field(alias="connectionSpecification")


def spec_types(connector_dir: Path) -> dict[str, str | None]:
    manifest = connector_dir / "connector.yaml"
    if manifest.is_file():
        document = yaml.safe_load(manifest.read_text(encoding="utf-8"))
        spec = _Nocode.model_validate(document).spec.connection_specification
    else:
        paths = list(connector_dir.glob("source_*/spec.json"))
        if not paths:
            return {}
        (path,) = paths
        spec = _Cdk.model_validate_json(path.read_text(encoding="utf-8")).connection_specification
    return {key: field.scalar_type() for key, field in spec.properties.items()}


def typed(value: JsonValue, kind: str | None) -> JsonValue:
    if not isinstance(value, str):
        return value
    if kind == "boolean" and value in ("true", "false"):
        return value == "true"
    if kind not in ("integer", "number"):
        return value
    try:
        number = json.loads(value)
    except json.JSONDecodeError:
        return value
    if isinstance(number, int) and not isinstance(number, bool):
        return number
    if kind == "number" and isinstance(number, float) and math.isfinite(number):
        return number
    return value


def compose(
    secret_data: dict, tenant_id: str, source_id: str, injected: dict, types: dict[str, str | None] | None = None
) -> dict:
    types = types or {}
    fields = {key: typed(value, types.get(key)) for key, value in secret_data.items()}
    return {**fields, **injected, TENANT_FIELD: tenant_id, SOURCE_FIELD: source_id}


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--tenant-id", required=True)
    parser.add_argument("--source-id", required=True)
    parser.add_argument("--injected-file", type=Path)
    parser.add_argument("--connector-dir", type=Path)
    args = parser.parse_args()

    try:
        secret_data = json.loads(sys.stdin.read().strip() or "{}") or {}
        injected_text = args.injected_file.read_text(encoding="utf-8") if args.injected_file else ""
        injected = json.loads(injected_text or "{}") or {}
    except json.JSONDecodeError as exc:
        print(f"compose_source_config: bad JSON: {exc}", file=sys.stderr)
        return 1

    try:
        types = spec_types(args.connector_dir) if args.connector_dir else {}
    except ValidationError as error:
        for problem in error.errors(include_input=False):
            path = ".".join(map(str, problem["loc"]))
            print(f"compose_source_config: the spec is not valid. loc={path} type={problem['type']}", file=sys.stderr)
        return 1
    except (OSError, ValueError, yaml.YAMLError) as exc:
        print(f"compose_source_config: the spec of {args.connector_dir} is unreadable: {exc}", file=sys.stderr)
        return 1

    print(json.dumps(compose(secret_data, args.tenant_id, args.source_id, injected, types)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
