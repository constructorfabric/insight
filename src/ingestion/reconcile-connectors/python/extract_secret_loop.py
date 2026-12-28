#!/usr/bin/env python3
"""Iterate K8s Secret list JSON and emit per-secret TSV with cfg-hash.

CLI:    extract_secret_loop.py [--legacy-tenant TENANT] [--preferred NAMESPACE]
                               [CONNECTOR=OWNER ...]
Stdin:  `kubectl get secret -l ... -o json` payload (an Items list) of the app
        namespace.
Fd 3:   with `--preferred`, the same payload of NAMESPACE, the namespace of the
        connector Secrets that the connectors service writes.
Stdout: TSV `connector\tsource_id\tsecret\tcfg_hash\ttenant` per
        labelled secret. `secret` is the Secret name for the app namespace and
        `NAMESPACE/name` for the preferred namespace. A secret with no connector
        annotation emits a WARN to stderr and is skipped — it names nothing this
        loop manages.
        The tenant is the `insight.cyberfabric.com/tenant` label, a UUID,
        emitted in its canonical form (tenant_id.py). A secret without the
        label takes `--legacy-tenant`, which the caller gives only for the app
        namespace. A secret with a bad label, or with no label and no legacy
        tenant, emits a WARN and its row with the cfg_hash and the tenant
        empty: the caller must not read its connector as removed. A secret
        with a bad source id emits that row with the source id empty too.
        A connector or source id that is not a slug is never printed.
        When a Secret of each namespace configures one (tenant, connector,
        source_id), the Secret of the preferred namespace wins, and stderr gets a
        WARN that names the ignored Secret.
        Each CONNECTOR=OWNER pair (a descriptor's `secret.from_connector`)
        repeats every OWNER row under CONNECTOR: the connector runs one
        instance per OWNER Secret, on the same credentials. A Secret of
        CONNECTOR wins over an OWNER Secret for the same (tenant, connector,
        source_id), and stderr gets a WARN that names both.
Exit:   1 when a listing is not JSON or not a Secret list; 0 otherwise.

A secret that names its connector but no source id is that connector's `main`
instance, which is the id its Airbyte source and connection are already named
by. Skipping it instead would take the connector out of the desired state
entirely, and a connector absent from the desired state is one the reconcile
loop deletes.

The cfg-hash is computed as a canonical SHA-256 of the secret's `.data` map
matching `compute_cfg_hash.py` byte-for-byte (keys sorted, base64 verbatim).
"""

import argparse
import hashlib
import json
import re
import sys
from dataclasses import dataclass, replace

import tenant_id
from pydantic import BaseModel, ConfigDict, JsonValue, ValidationError

#: INVARIANT: the same fallback `reconcile_compute_source_id` applies. Two
#: places deciding what an unannotated instance is called is two names for one
#: thing — and the ledger would then record it under a different id from the one
#: its Airbyte source carries.
DEFAULT_SOURCE_ID = "main"
TENANT_LABEL = "insight.cyberfabric.com/tenant"
CONNECTOR_ANNOTATION = "insight.cyberfabric.com/connector"
SOURCE_ID_ANNOTATION = "insight.cyberfabric.com/source-id"
#: INVARIANT: the rule of `is_slug` in the connectors service; both read
#: `testdata/source-ids.json`. A value outside it can split the TSV row and
#: name another tenant.
SLUG = re.compile(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?")


class Metadata(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    name: str = ""
    annotations: dict[str, str] = {}
    labels: dict[str, str] = {}


class Secret(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    metadata: Metadata = Metadata()
    data: dict[str, JsonValue] = {}


class SecretList(BaseModel):
    model_config = ConfigDict(frozen=True, extra="ignore")

    items: list[Secret] = []


def is_slug(value: str) -> bool:
    return SLUG.fullmatch(value) is not None


def _canonical_cfg_hash(secret_data: dict[str, JsonValue]) -> str:
    canonical = json.dumps(secret_data, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(canonical.encode("utf-8")).hexdigest()


def _borrowers(pairs: list[str]) -> dict[str, list[str]]:
    by_owner: dict[str, list[str]] = {}
    for pair in pairs:
        connector, _, owner = pair.partition("=")
        by_owner.setdefault(owner, []).append(connector)
    return by_owner


@dataclass(frozen=True)
class Claim:
    connector: str
    source_id: str
    secret: str
    cfg_hash: str
    tenant: str

    @property
    def instance(self) -> tuple[str, str, str]:
        return (self.tenant, self.connector, self.source_id)


def _claims(listing: str, prefix: str, legacy_tenant: str) -> list[Claim]:
    claims = []
    for item in SecretList.model_validate_json(listing).items:
        name = prefix + item.metadata.name
        connector = item.metadata.annotations.get(CONNECTOR_ANNOTATION)
        if not connector:
            sys.stderr.write(f"WARN: secret {name} missing connector annotation, skip\n")
            continue
        if not is_slug(connector):
            sys.stderr.write(f"WARN: secret {name} has an invalid {CONNECTOR_ANNOTATION} annotation, skip\n")
            continue
        label = item.metadata.labels.get(TENANT_LABEL)
        tenant = (legacy_tenant or None) if label is None else tenant_id.canonical(label)
        source_id = item.metadata.annotations.get(SOURCE_ID_ANNOTATION) or DEFAULT_SOURCE_ID
        if not is_slug(source_id):
            sys.stderr.write(
                f"WARN: secret {name} has an invalid {SOURCE_ID_ANNOTATION} annotation. Reconcile does not apply it.\n"
            )
            source_id = tenant = cfg_hash = ""
        elif tenant is None:
            sys.stderr.write(f"WARN: secret {name} has no valid {TENANT_LABEL} label. Reconcile does not apply it.\n")
            tenant = cfg_hash = ""
        else:
            cfg_hash = _canonical_cfg_hash(item.data)
        claims.append(Claim(connector, source_id, name, cfg_hash, tenant))
    return claims


def _without_replaced(legacy: list[Claim], preferred: list[Claim]) -> list[Claim]:
    winners = {claim.instance: claim.secret for claim in preferred if claim.tenant}
    kept = []
    for claim in legacy:
        winner = winners.get(claim.instance) if claim.tenant else None
        if winner is None:
            kept.append(claim)
            continue
        sys.stderr.write(
            f"WARN: secret {claim.secret} is ignored. Secret {winner} configures instance "
            f"{claim.connector}/{claim.source_id} of tenant {claim.tenant}.\n"
        )
    return kept


def _with_borrowed(claims: list[Claim], borrowers: dict[str, list[str]]) -> list[Claim]:
    own = {claim.instance: claim.secret for claim in claims if claim.tenant}
    rows = []
    for claim in claims:
        rows.append(claim)
        for connector in borrowers.get(claim.connector, []):
            borrowed = replace(claim, connector=connector)
            winner = own.get(borrowed.instance)
            if winner is None:
                rows.append(borrowed)
                continue
            sys.stderr.write(
                f"WARN: secret {claim.secret} does not configure instance {connector}/{claim.source_id} "
                f"of tenant {claim.tenant}. Secret {winner} configures it.\n"
            )
    return rows


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--legacy-tenant", default="")
    parser.add_argument("--preferred", default="", metavar="NAMESPACE")
    parser.add_argument("borrowers", nargs="*", metavar="CONNECTOR=OWNER")
    args = parser.parse_args()
    try:
        claims = _claims(sys.stdin.read(), "", args.legacy_tenant)
        if args.preferred:
            with open(3, encoding="utf-8") as listing:
                preferred = _claims(listing.read(), f"{args.preferred}/", "")
            claims = [*_without_replaced(claims, preferred), *preferred]
    except ValidationError as error:
        for problem in error.errors(include_input=False):
            path = ".".join(map(str, problem["loc"]))
            sys.stderr.write(f"extract_secret_loop: a Secret listing is not valid. loc={path} type={problem['type']}\n")
        return 1
    for claim in _with_borrowed(claims, _borrowers(args.borrowers)):
        print(f"{claim.connector}\t{claim.source_id}\t{claim.secret}\t{claim.cfg_hash}\t{claim.tenant}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
