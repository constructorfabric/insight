#!/usr/bin/env python3
"""Compose an Airbyte source config from a K8s Secret's data plus platform fields.

CLI:
  compose_source_config.py --tenant-id T --source-id S [--injected-file PATH]

Stdin:  the Secret's decoded stringData object (extract_secret_data.py output).
Stdout: the source config as JSON.
Exit:   0 on success, 1 on JSON decode error.

The Secret carries connector-specific credentials only. Identity
(`insight_tenant_id`, `insight_source_id`) and the fields in `--injected-file` are
platform-owned: they are added here so an operator never duplicates them into
the Secret payload.
"""

import argparse
import json
import sys
from pathlib import Path

TENANT_FIELD = "insight_tenant_id"
SOURCE_FIELD = "insight_source_id"
PLATFORM_FIELDS = frozenset({TENANT_FIELD, SOURCE_FIELD})


def compose(secret_data: dict, tenant_id: str, source_id: str, injected: dict) -> dict:
    return {**secret_data, **injected, TENANT_FIELD: tenant_id, SOURCE_FIELD: source_id}


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--tenant-id", required=True)
    parser.add_argument("--source-id", required=True)
    parser.add_argument("--injected-file", type=Path)
    args = parser.parse_args()

    try:
        secret_data = json.loads(sys.stdin.read().strip() or "{}") or {}
        injected_text = args.injected_file.read_text(encoding="utf-8") if args.injected_file else ""
        injected = json.loads(injected_text or "{}") or {}
    except json.JSONDecodeError as exc:
        print(f"compose_source_config: bad JSON: {exc}", file=sys.stderr)
        return 1

    print(json.dumps(compose(secret_data, args.tenant_id, args.source_id, injected)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
