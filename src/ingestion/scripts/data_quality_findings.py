"""Emit one structured finding per data-quality check from dbt's artifacts.

Reads target/run_results.json and target/manifest.json relative to the cwd
(the dbt project dir), not dbt's logger, so each finding is one line in the
agreed shape — queryable as `| json | fields_event="data_quality_finding"`
(Loki flattens nested keys with `fields_`). One `data_quality_run` line per
invocation then reports whether the run itself worked, apart from any finding.

A finding names one tenant. The failing rows of a check are counted per
`insight_tenant_id` in its audit relation, and each tenant gets its own finding.
A check whose rows carry no tenant reports the install tenant (INSIGHT_TENANT_ID).
A passing check, and a tenant with no failing rows, gets a passing finding for
each tenant in INSIGHT_TENANTS, so each per-tenant alert resolves.
"""

from __future__ import annotations

import argparse
import json
import logging
import os
import sys
from dataclasses import dataclass
from enum import StrEnum
from pathlib import Path
from uuid import UUID

import insight_logging
from audit_tenants import AuditReader, AuditReadError, Connection, HttpAuditReader

QUALITY_TAGS = frozenset({"data_quality", "connector_quality"})


class Scope(StrEnum):
    POST_SYNC = "post_sync"
    SCHEDULED = "scheduled"


@dataclass(frozen=True)
class Invocation:
    scope: Scope
    connector: str
    dbt_exit_code: int


def parse_args(argv: list[str]) -> Invocation:
    parser = argparse.ArgumentParser()
    parser.add_argument("--scope", type=Scope, choices=list(Scope), required=True)
    parser.add_argument("--connector", default="")
    parser.add_argument("--dbt-exit-code", type=int, required=True)
    args = parser.parse_args(argv)
    return Invocation(scope=args.scope, connector=args.connector, dbt_exit_code=args.dbt_exit_code)


@dataclass(frozen=True)
class TenantRows:
    tenant_id: str | None
    rows: int
    status: str


@dataclass(frozen=True)
class Tenants:
    """The install tenant and every tenant the install serves."""

    install: str | None
    known: tuple[str, ...] = ()

    def every(self) -> tuple[str | None, ...]:
        return tuple(sorted({self.install, *self.known}, key=lambda tenant: tenant or ""))


def tenants_from_env() -> Tenants:
    """INSIGHT_TENANT_ID and INSIGHT_TENANTS (a JSON list of tenant UUIDs, from the chart)."""
    install = insight_logging.tenant_from_env()
    raw = os.environ.get("INSIGHT_TENANTS", "").strip()
    if not raw:
        return Tenants(install)
    try:
        listed = json.loads(raw)
        if not isinstance(listed, list):
            raise ValueError("not a list")
        known = tuple(str(UUID(str(tenant))) for tenant in listed)
    except ValueError:
        raise ValueError("INSIGHT_TENANTS is not a JSON list of tenant UUIDs") from None
    return Tenants(install, known)


def split_by_tenant(status: str, failures: int, by_tenant: dict[str, int] | None, tenants: Tenants) -> list[TenantRows]:
    """One entry per tenant, so no finding counts the rows of two tenants.

    Every tenant of the install gets an entry when the check passes or splits:
    its finding resolves when only another tenant still fails. A row without a
    tenant value is the install's.
    """
    install = tenants.install
    if status == "pass":
        return [TenantRows(tenant, 0, status) for tenant in tenants.every()]
    if by_tenant is None:
        return [TenantRows(install, failures, status)]

    counts: dict[str | None, int] = dict.fromkeys(tenants.every(), 0)
    for tenant, rows in by_tenant.items():
        owner = tenant or install
        counts[owner] = counts.get(owner, 0) + rows
    if failures and not any(counts.values()):
        return [TenantRows(install, failures, status)]

    ordered = sorted(counts.items(), key=lambda item: item[0] or "")
    return [TenantRows(tenant, rows, status if rows else "pass") for tenant, rows in ordered]


class _Unreadable:
    """Stands in for the audit reader when the step has no warehouse connection."""

    def __init__(self, reason: str) -> None:
        self._reason = reason

    def rows_by_tenant(self, relation: str) -> dict[str, int] | None:
        raise AuditReadError(self._reason)


def audit_reader_from_env() -> AuditReader:
    try:
        return HttpAuditReader(Connection.from_env())
    except (KeyError, ValueError) as error:
        return _Unreadable(f"the step has no warehouse connection ({type(error).__name__})")


def findings_logger() -> logging.Logger:
    log = insight_logging.configure("dbt")
    # INVARIANT: the Grafana data-quality rules resolve on the latest finding and
    # run line, passes included, so these lines must survive a warn/error install level.
    log.setLevel(logging.INFO)
    return log


def emit_findings(
    log: logging.Logger, invocation: Invocation, run_results: dict, nodes: dict, reader: AuditReader, tenants: Tenants
) -> int:
    run_id = run_results["metadata"].get("invocation_id")
    errored = 0

    for result in run_results["results"]:
        node = nodes.get(result["unique_id"])
        if not node or node.get("resource_type") != "test":
            continue
        # `connector_quality` is the per-connector catalog: checks that need a
        # connector's own bronze/staging and so cannot live in `data_quality`,
        # which must pass on a tenant where that connector is absent. Findings
        # from both carry the same shape.
        if not (QUALITY_TAGS & set(node.get("tags") or [])):
            continue

        status = result.get("status")
        if status == "error":
            errored += 1

        failures = result.get("failures") or 0
        relation = result.get("relation_name")
        by_tenant = None
        if status not in ("pass", "error") and relation:
            try:
                by_tenant = reader.rows_by_tenant(relation)
            except AuditReadError as error:
                errored += 1
                log.error(
                    "Audit relation read failed. The finding names the install tenant.",
                    extra={"check_id": node.get("name"), "audit_relation": relation, "reason": str(error)},
                )

        config = node.get("config") or {}
        meta = config.get("meta") or {}
        for share in split_by_tenant(status, failures, by_tenant, tenants):
            level = log.info if share.status == "pass" else log.warning
            level(
                "data quality finding",
                extra={
                    "event": "data_quality_finding",
                    "tenant_id": share.tenant_id,
                    "run_id": run_id,
                    "scope": invocation.scope.value,
                    "connector": invocation.connector,
                    "check_id": node.get("name"),
                    "title": meta.get("title", node.get("name")),
                    "domain": meta.get("domain", "unknown"),
                    "category": meta.get("category", "uncategorized"),
                    "gate": config.get("severity"),
                    "tier": meta.get("tier", "warn"),
                    "status": share.status,
                    "rows_violating": share.rows,
                    "duration_ms": round((result.get("execution_time") or 0) * 1000),
                    "audit_relation": relation,
                    "remediation": meta.get("remediation"),
                },
            )
    return errored


def emit_run(log: logging.Logger, invocation: Invocation, run_id: str | None, errored: int, reason: str | None) -> None:
    failed = reason is not None
    level = log.error if failed else log.info
    level(
        "data quality run failed" if failed else "data quality run completed",
        extra={
            "event": "data_quality_run",
            "run_id": run_id,
            "scope": invocation.scope.value,
            "connector": invocation.connector,
            "dbt_exit_code": invocation.dbt_exit_code,
            "checks_errored": errored,
            "failed": int(failed),
            "reason": reason,
        },
    )


def failure_reason(invocation: Invocation, errored: int) -> str | None:
    if errored:
        return f"{errored} check(s) errored or could not be split by tenant"
    if invocation.dbt_exit_code != 0:
        return f"dbt test exited {invocation.dbt_exit_code}"
    return None


def main(argv: list[str]) -> int:
    invocation = parse_args(argv)
    log = findings_logger()

    try:
        run_results = json.loads(Path("target/run_results.json").read_text())
        nodes = json.loads(Path("target/manifest.json").read_text())["nodes"]
    except (OSError, ValueError, KeyError) as exc:
        emit_run(log, invocation, None, 0, f"dbt left no readable artifacts ({type(exc).__name__}); no check ran")
        return 0

    run_id = run_results["metadata"].get("invocation_id")
    try:
        tenants = tenants_from_env()
    except ValueError as exc:
        emit_run(log, invocation, run_id, 0, f"{exc}; no finding was written")
        return 0

    errored = emit_findings(log, invocation, run_results, nodes, audit_reader_from_env(), tenants)
    emit_run(log, invocation, run_id, errored, failure_reason(invocation, errored))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
