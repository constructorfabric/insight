#!/usr/bin/env python3
"""Iterate K8s Secret list JSON and emit per-secret TSV with cfg-hash.

CLI:    extract_secret_loop.py [--legacy-tenant TENANT] [CONNECTOR=OWNER ...]
Stdin:  `kubectl get secret -l ... -o json` payload (an Items list).
Stdout: TSV `connector\tsource_id\tsecret_name\tcfg_hash\ttenant` per
        labelled secret. A secret with no connector annotation emits a WARN to
        stderr and is skipped — it names nothing this loop manages.
        The tenant is the `insight.cyberfabric.com/tenant` label, a UUID,
        emitted in its canonical form (tenant_id.py). A secret without the
        label takes `--legacy-tenant`, which the caller gives only for the app
        namespace. A secret with a bad label, or with no label and no legacy
        tenant, emits a WARN and its row with the cfg_hash and the tenant
        empty: the caller must not read its connector as removed. A secret
        with a bad source id emits that row with the source id empty too.
        A connector or source id that is not a slug is never printed.
        Each CONNECTOR=OWNER pair (a descriptor's `secret.from_connector`)
        repeats every OWNER row under CONNECTOR: the connector runs one
        instance per OWNER Secret, on the same credentials.
Exit:   0 always; 1 on JSON decode error.

A secret that names its connector but no source id is that connector's `main`
instance, which is the id its Airbyte source and connection are already named
by. Skipping it instead would take the connector out of the desired state
entirely, and a connector absent from the desired state is one the reconcile
loop deletes.

The cfg-hash is computed as a canonical SHA-256 of the secret's `.data` map
matching `compute_cfg_hash.py` byte-for-byte (keys sorted, base64 verbatim).
"""

import hashlib
import json
import re
import sys
from typing import Any

import tenant_id

#: INVARIANT: the same fallback `reconcile_compute_source_id` applies. Two
#: places deciding what an unannotated instance is called is two names for one
#: thing — and the ledger would then record it under a different id from the one
#: its Airbyte source carries.
DEFAULT_SOURCE_ID = "main"
TENANT_LABEL = "insight.cyberfabric.com/tenant"
CONNECTOR_ANNOTATION = "insight.cyberfabric.com/connector"
SOURCE_ID_ANNOTATION = "insight.cyberfabric.com/source-id"
#: INVARIANT: the rule of `Slug::parse` in the connectors service. A value
#: outside it can split the TSV row and name another tenant.
SLUG = re.compile(r"[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?")


def _slug(value: object) -> bool:
    return isinstance(value, str) and SLUG.fullmatch(value) is not None


def _canonical_cfg_hash(secret_data: dict[str, Any]) -> str:
    canonical = json.dumps(secret_data, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(canonical.encode("utf-8")).hexdigest()


def _borrowers(pairs: list[str]) -> dict[str, list[str]]:
    by_owner: dict[str, list[str]] = {}
    for pair in pairs:
        connector, _, owner = pair.partition("=")
        by_owner.setdefault(owner, []).append(connector)
    return by_owner


def main() -> int:
    args = sys.argv[1:]
    legacy_tenant = ""
    if args[:1] == ["--legacy-tenant"]:
        legacy_tenant, args = args[1] if len(args) > 1 else "", args[2:]
    borrowers = _borrowers(args)
    try:
        data = json.load(sys.stdin)
    except json.JSONDecodeError as exc:
        sys.stderr.write(f"extract_secret_loop: bad JSON on stdin: {exc}\n")
        return 1
    for item in data.get("items", []):
        md = item.get("metadata", {}) or {}
        name: str = md.get("name", "")
        annotations: dict[str, Any] = md.get("annotations", {}) or {}
        connector = annotations.get(CONNECTOR_ANNOTATION)
        if not connector:
            sys.stderr.write(f"WARN: secret {name} missing connector annotation, skip\n")
            continue
        if not _slug(connector):
            sys.stderr.write(f"WARN: secret {name} has an invalid {CONNECTOR_ANNOTATION} annotation, skip\n")
            continue
        labels: dict[str, Any] = md.get("labels", {}) or {}
        label = labels.get(TENANT_LABEL)
        if label is None:
            tenant = legacy_tenant or None
        else:
            tenant = tenant_id.canonical(label) if isinstance(label, str) else None
        source_id = annotations.get(SOURCE_ID_ANNOTATION) or DEFAULT_SOURCE_ID
        if not _slug(source_id):
            sys.stderr.write(
                f"WARN: secret {name} has an invalid {SOURCE_ID_ANNOTATION} annotation. Reconcile does not apply it.\n"
            )
            source_id = tenant = cfg_hash = ""
        elif tenant is None:
            sys.stderr.write(f"WARN: secret {name} has no valid {TENANT_LABEL} label. Reconcile does not apply it.\n")
            tenant = cfg_hash = ""
        else:
            cfg_hash = _canonical_cfg_hash(item.get("data", {}) or {})
        for each in [connector, *borrowers.get(connector, [])]:
            print(f"{each}\t{source_id}\t{name}\t{cfg_hash}\t{tenant}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
