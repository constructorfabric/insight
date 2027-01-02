from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from collections import Counter
from collections.abc import Mapping
from dataclasses import dataclass
from typing import Literal, NamedTuple
from uuid import UUID, uuid4

import pymysql
from instance_resources import AIRBYTE_MANAGED, DEPLOYMENT_RESOURCES
from read_connector_schedules import MAX_ROWS, ScheduleReadError
from schedule_database import connect, install_tenant
from schedule_lock import PARENT_SESSION_ENV, cutover_lock, instance_lock, lock_timeout_secs

MANAGED = "insight.cyberfabric.com/suspension-managed"
CHOICE = "insight.cyberfabric.com/suspension-choice"
REVISION = "insight.cyberfabric.com/suspension-revision"
# INVARIANT: the mark that _argo_delete_cronworkflow_named in lib/argo.sh writes. Its suspend is no operator pause.
RETIRED = "insight.cyberfabric.com/retired"


@dataclass(frozen=True)
class Suspension:
    manual: bool
    legacy: bool
    technical: bool
    choice: str
    tenant: bool = False
    settings_unapplied: bool = False

    @property
    def effective(self) -> bool:
        return self.manual or self.legacy or self.technical or self.tenant or self.settings_unapplied

    @property
    def blocks_runs(self) -> bool:
        return self.technical or self.tenant


def suspended_tenants(env: Mapping[str, str]) -> frozenset[bytes]:
    """Tenants with tenants[].suspended in the chart (#4390): a JSON list of UUIDs."""
    return frozenset(UUID(value).bytes for value in json.loads(env.get("INSIGHT_SUSPENDED_TENANTS") or "[]"))


def read(connection: pymysql.Connection, tenant: bytes, connector: str, source_id: str) -> Suspension:
    with connection.cursor() as cursor:
        cursor.execute(
            """SELECT COALESCE(s.manual_paused, FALSE), COALESCE(s.legacy_paused, FALSE),
                 COALESCE(p.phase = 'active' OR (p.phase = 'catalog'
                   AND NOT (s.catalog_generation <=> p.generation)), FALSE),
                 COALESCE(s.manual_revision, '0'), COALESCE(s.settings_unapplied OR s.bundle_unapplied, FALSE)
               FROM (SELECT 1 AS id) AS scope
               LEFT JOIN connector_cutover_pause p ON p.id = scope.id
               LEFT JOIN connector_suspensions s
                 ON s.insight_tenant_id = %s AND s.connector = %s AND s.source_id = %s""",
            (tenant, connector, source_id),
        )
        manual, legacy, technical, choice, settings_unapplied = cursor.fetchone()
    return Suspension(
        bool(manual),
        bool(legacy),
        bool(technical),
        choice,
        tenant in suspended_tenants(os.environ),
        bool(settings_unapplied),
    )


def catalog_generation(connection: pymysql.Connection) -> str | None:
    with connection.cursor() as cursor:
        cursor.execute("SELECT generation FROM connector_cutover_pause WHERE id = 1", None)
        row = cursor.fetchone()
    return row[0] if row else None


def mark_catalog_ready(
    connection: pymysql.Connection, tenant: bytes, connector: str, source_id: str, generation: str
) -> None:
    with connection.cursor() as cursor:
        cursor.execute(
            """INSERT INTO connector_suspensions (insight_tenant_id, connector, source_id, catalog_generation)
               SELECT %s, %s, %s, generation FROM connector_cutover_pause WHERE id = 1 AND generation = %s
               ON DUPLICATE KEY UPDATE catalog_generation = VALUES(catalog_generation)""",
            (tenant, connector, source_id, generation),
        )


def source_id_of(job: dict) -> str | None:
    parameters = job["spec"].get("workflowSpec", {}).get("arguments", {}).get("parameters", [])
    return next((each.get("value") for each in parameters if each.get("name") == "insight_source_id"), None)


def instance_cronworkflows(namespace: str, tenant: str, connector: str, source_id: str | None) -> list[dict]:
    """The sync CronWorkflows of one instance under every name it had."""
    selector = (
        f"app.kubernetes.io/component=connector-sync,insight.cyberfabric.com/tenant={tenant},"
        f"insight.cyberfabric.com/connector={connector}"
    )
    result = subprocess.run(
        ["kubectl", "-n", namespace, "get", "cronworkflows.argoproj.io", "-l", selector, "-o", "json"],
        capture_output=True,
        text=True,
        check=True,
        timeout=30,
    )
    return [job for job in json.loads(result.stdout)["items"] if source_id_of(job) == source_id]


def cronworkflow(namespace: str, name: str) -> dict | None:
    result = subprocess.run(
        ["kubectl", "-n", namespace, "get", "cronworkflow", name, "--ignore-not-found", "-o", "json"],
        capture_output=True,
        text=True,
        check=True,
        timeout=30,
    )
    return json.loads(result.stdout) if result.stdout.strip() else None


def paused_by_operator(job: dict) -> bool:
    return bool(job["spec"].get("suspend")) and job["metadata"].get("annotations", {}).get(RETIRED) != "true"


def remember_legacy(connection: pymysql.Connection, tenant: bytes, connector: str, source_id: str, job: dict) -> None:
    if not paused_by_operator(job) or job["metadata"].get("annotations", {}).get(MANAGED) == "true":
        return
    with connection.cursor() as cursor:
        cursor.execute(
            """INSERT INTO connector_suspensions (insight_tenant_id, connector, source_id, legacy_paused)
               VALUES (%s, %s, %s, TRUE) ON DUPLICATE KEY UPDATE legacy_paused = TRUE""",
            (tenant, connector, source_id),
        )


def patch(job: dict, suspended: bool, choice: str, manifest: dict | None = None) -> None:
    metadata = job["metadata"]
    annotations = {MANAGED: "true", REVISION: str(uuid4()), CHOICE: choice}
    payload = {
        "metadata": {
            "uid": metadata["uid"],
            "resourceVersion": metadata["resourceVersion"],
            "annotations": annotations,
        },
        "spec": {"suspend": suspended},
    }
    if manifest is not None:
        rendered = manifest["metadata"]
        payload["metadata"]["labels"] = rendered["labels"]
        annotations.update({DEPLOYMENT_RESOURCES: None, AIRBYTE_MANAGED: None})
        annotations.update(rendered["annotations"])
        workflow = manifest["spec"]["workflowSpec"]
        retired = {key: None for key in job["spec"]["workflowSpec"] if key not in workflow}
        payload["spec"] = manifest["spec"] | {"suspend": suspended, "workflowSpec": workflow | retired}
    result = subprocess.run(
        [
            "kubectl",
            "-n",
            metadata["namespace"],
            "patch",
            "cronworkflow",
            metadata["name"],
            "--type",
            "merge",
            "-p",
            json.dumps(payload),
        ],
        capture_output=True,
        text=True,
        check=True,
        timeout=30,
    )
    print(result.stdout, end="")


def sync(
    connection: pymysql.Connection,
    tenant: bytes,
    connector: str,
    source_id: str,
    job: dict,
    manifest: dict | None = None,
) -> None:
    metadata = job["metadata"]
    for attempt in range(2):
        remember_legacy(connection, tenant, connector, source_id, job)
        state = read(connection, tenant, connector, source_id)
        try:
            patch(job, state.effective, state.choice, manifest)
            return
        except subprocess.CalledProcessError as error:
            if attempt or "(Conflict)" not in error.stderr:
                raise
            job = cronworkflow(metadata["namespace"], metadata["name"])
            if job is None or job["metadata"]["uid"] != metadata["uid"]:
                raise


def suspend_unapplied_settings(
    connection: pymysql.Connection, tenant: bytes, tenant_label: str, connector: str, source_id: str, namespace: str
) -> None:
    with instance_lock(
        connection,
        tenant,
        connector,
        source_id,
        os.environ.get(PARENT_SESSION_ENV),
        timeout_secs=lock_timeout_secs(os.environ),
    ):
        with connection.cursor() as cursor:
            cursor.execute(
                """INSERT INTO connector_suspensions (insight_tenant_id, connector, source_id, settings_unapplied)
                   VALUES (%s, %s, %s, TRUE) ON DUPLICATE KEY UPDATE settings_unapplied = TRUE""",
                (tenant, connector, source_id),
            )
        for job in instance_cronworkflows(namespace, tenant_label, connector, source_id):
            sync(connection, tenant, connector, source_id, job)


def lift_unapplied_settings(connection: pymysql.Connection, tenant: bytes, connector: str, source_id: str) -> None:
    with (
        instance_lock(
            connection,
            tenant,
            connector,
            source_id,
            os.environ.get(PARENT_SESSION_ENV),
            timeout_secs=lock_timeout_secs(os.environ),
        ),
        connection.cursor() as cursor,
    ):
        cursor.execute(
            """UPDATE connector_suspensions SET settings_unapplied = FALSE
               WHERE insight_tenant_id = %s AND connector = %s AND source_id = %s""",
            (tenant, connector, source_id),
        )


def unapplied(connection: pymysql.Connection, tenant: bytes) -> list[tuple[str, str]]:
    with connection.cursor() as cursor:
        cursor.execute(
            """SELECT connector, source_id FROM connector_suspensions
               WHERE insight_tenant_id = %s AND settings_unapplied LIMIT %s""",
            (tenant, MAX_ROWS),
        )
        return [(connector, source_id) for connector, source_id in cursor.fetchall()]


class Part(NamedTuple):
    connector: str
    source_id: str
    secret: str


class Marks(NamedTuple):
    settings_unapplied: bool = False
    bundle_unapplied: bool = False


def bundle_changes(parts: list[Part], marks: Mapping[tuple[str, str], Marks]) -> dict[Part, bool]:
    """The bundle_unapplied mark of each part whose mark does not match the other parts on its Secret."""
    held = {part: marks.get((part.connector, part.source_id), Marks()) for part in parts}
    failed = Counter((part.source_id, part.secret) for part in parts if held[part].settings_unapplied)
    others_failed = {part: failed[part.source_id, part.secret] - held[part].settings_unapplied for part in parts}
    return {part: count > 0 for part, count in others_failed.items() if (count > 0) != held[part].bundle_unapplied}


def read_marks(connection: pymysql.Connection, tenant: bytes) -> dict[tuple[str, str], Marks]:
    with connection.cursor() as cursor:
        cursor.execute(
            """SELECT connector, source_id, settings_unapplied, bundle_unapplied FROM connector_suspensions
               WHERE insight_tenant_id = %s AND (settings_unapplied OR bundle_unapplied) LIMIT %s""",
            (tenant, MAX_ROWS + 1),
        )
        rows = cursor.fetchall()
    if len(rows) > MAX_ROWS:
        raise ScheduleReadError("mark snapshot exceeds limit")
    return {(connector, source): Marks(bool(own), bool(other)) for connector, source, own, other in rows}


def settle_bundles(
    connection: pymysql.Connection, tenant: bytes, tenant_label: str, parts: list[Part], namespace: str
) -> None:
    for part in bundle_changes(parts, read_marks(connection, tenant)):
        connector, source_id, _ = part
        # INVARIANT: one instance lock at a time, so two runs cannot wait on each other. The marks are read under it.
        with instance_lock(connection, tenant, connector, source_id, timeout_secs=lock_timeout_secs(os.environ)):
            stop = bundle_changes(parts, read_marks(connection, tenant)).get(part)
            if stop is None:
                continue
            with connection.cursor() as cursor:
                cursor.execute(
                    """INSERT INTO connector_suspensions (insight_tenant_id, connector, source_id, bundle_unapplied)
                       VALUES (%s, %s, %s, %s) ON DUPLICATE KEY UPDATE bundle_unapplied = VALUES(bundle_unapplied)""",
                    (tenant, connector, source_id, stop),
                )
            for job in instance_cronworkflows(namespace, tenant_label, connector, source_id):
                if job["metadata"].get("annotations", {}).get(RETIRED) != "true":
                    sync(connection, tenant, connector, source_id, job)


def set_phase(connection: pymysql.Connection, command: Literal["start", "catalog", "abort"]) -> None:
    with cutover_lock(connection, timeout_secs=lock_timeout_secs(os.environ)), connection.cursor() as cursor:
        if command == "abort":
            cursor.execute("DELETE FROM connector_cutover_pause WHERE id = 1", None)
        elif command == "start":
            cursor.execute(
                """INSERT INTO connector_cutover_pause (id, phase, generation) VALUES (1, 'active', %s)
                   ON DUPLICATE KEY UPDATE generation = IF(phase = 'catalog', VALUES(generation), generation),
                       phase = 'active'""",
                (str(uuid4()),),
            )
        else:
            cursor.execute(
                """INSERT INTO connector_cutover_pause (id, phase, generation) VALUES (1, 'catalog', %s)
                   ON DUPLICATE KEY UPDATE phase = 'catalog'""",
                (str(uuid4()),),
            )


def apply_cutover(
    connection: pymysql.Connection, tenant: bytes, namespace: str, name: str, *, starting: bool, was_suspended: bool
) -> None:
    job = cronworkflow(namespace, name)
    if job is None:
        return
    connector = job["metadata"].get("labels", {}).get("insight.cyberfabric.com/connector")
    source_id = source_id_of(job)
    if not connector or not source_id:
        patch(job, starting or was_suspended, "0")
        return

    with instance_lock(connection, tenant, connector, source_id, timeout_secs=lock_timeout_secs(os.environ)):
        job = cronworkflow(namespace, name)
        if job is None:
            return
        sync(connection, tenant, connector, source_id, job)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "command",
        choices=(
            "start",
            "catalog",
            "abort",
            "suspend",
            "restore",
            "generation",
            "settings-unapplied",
            "settings-applied",
            "unapplied",
            "settle-bundles",
        ),
    )
    parser.add_argument("--namespace")
    parser.add_argument("--name")
    parser.add_argument("--tenant")
    parser.add_argument("--connector")
    parser.add_argument("--source-id")
    parser.add_argument("--was-suspended", action="store_true")
    args = parser.parse_args()
    try:
        with connect(os.environ, lock_timeout_secs=lock_timeout_secs(os.environ)) as connection:
            if args.command in ("suspend", "restore"):
                if not args.namespace or not args.name:
                    parser.error("suspend and restore require --namespace and --name")
                apply_cutover(
                    connection,
                    install_tenant(os.environ),
                    args.namespace,
                    args.name,
                    starting=args.command == "suspend",
                    was_suspended=args.was_suspended,
                )
            elif args.command == "settings-unapplied":
                if not args.namespace or not args.tenant or not args.connector or not args.source_id:
                    parser.error("settings-unapplied requires --namespace, --tenant, --connector and --source-id")
                suspend_unapplied_settings(
                    connection, install_tenant(os.environ), args.tenant, args.connector, args.source_id, args.namespace
                )
            elif args.command == "settings-applied":
                if not args.connector or not args.source_id:
                    parser.error("settings-applied requires --connector and --source-id")
                lift_unapplied_settings(connection, install_tenant(os.environ), args.connector, args.source_id)
            elif args.command == "unapplied":
                for connector, source_id in unapplied(connection, install_tenant(os.environ)):
                    print(f"{connector}\t{source_id}")
            elif args.command == "settle-bundles":
                if not args.namespace or not args.tenant:
                    parser.error("settle-bundles requires --namespace and --tenant")
                parts = [Part(*line.rstrip("\n").split("\t")) for line in sys.stdin]
                settle_bundles(connection, install_tenant(os.environ), args.tenant, parts, args.namespace)
            elif args.command == "generation":
                print(catalog_generation(connection) or "")
            else:
                set_phase(connection, args.command)
    except (KeyError, OSError, ScheduleReadError, ValueError, pymysql.MySQLError, subprocess.SubprocessError) as error:
        reason = str(error) if isinstance(error, ScheduleReadError) else type(error).__name__
        print(f"connector suspension failed: {reason}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
