from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from collections.abc import Mapping
from pathlib import Path
from typing import TYPE_CHECKING, Any

import connector_suspension as suspension
import yaml
from instance_resources import AIRBYTE_MANAGED, InstanceResources, render_resources
from read_connector_schedules import ScheduleReadError, validate_response
from schedule_database import connect, install_tenant
from schedule_lock import LOCK_TIMEOUT_SECS, PARENT_SESSION_ENV, cutover_lock, instance_lock

if TYPE_CHECKING:
    import pymysql

TENANT_CONNECTOR_LABELS = (
    "app.kubernetes.io/component",
    "insight.cyberfabric.com/tenant",
    "insight.cyberfabric.com/connector",
)


def apply(manifest: str) -> None:
    subprocess.run(["kubectl", "apply", "-f", "-"], input=manifest, text=True, check=True, timeout=60)


def render_schedule(manifest: str, crons: tuple[str, ...]) -> str:
    document = yaml.safe_load(manifest)
    if crons:
        document["spec"]["schedules"] = list(crons)
        document["metadata"]["annotations"]["insight.cyberfabric.com/schedule-origin"] = "api"
    return yaml.safe_dump(document, sort_keys=False)


def create(manifest: str) -> None:
    subprocess.run(["kubectl", "create", "-f", "-"], input=manifest, text=True, check=True, timeout=60)


def parameter(job: dict[str, Any], name: str) -> str | None:
    parameters = job["spec"].get("workflowSpec", {}).get("arguments", {}).get("parameters", [])
    return next((each.get("value") for each in parameters if each.get("name") == name), None)


def predecessors(document: dict[str, Any]) -> list[dict[str, Any]]:
    metadata = document["metadata"]
    selector = ",".join(f"{label}={metadata['labels'][label]}" for label in TENANT_CONNECTOR_LABELS)
    result = subprocess.run(
        ["kubectl", "-n", metadata["namespace"], "get", "cronworkflows.argoproj.io", "-l", selector, "-o", "json"],
        capture_output=True,
        text=True,
        check=True,
        timeout=30,
    )
    source_id = parameter(document, "insight_source_id")
    return [
        job
        for job in json.loads(result.stdout)["items"]
        if job["metadata"]["name"] != metadata["name"] and parameter(job, "insight_source_id") == source_id
    ]


def manages_airbyte_sizes(job: dict[str, Any]) -> bool:
    if job["metadata"].get("annotations", {}).get(AIRBYTE_MANAGED) == "true":
        return True
    resources = parameter(job, "sync_resources")
    return bool(resources) and InstanceResources.model_validate_json(resources).has_airbyte_sizes()


def clear_airbyte_sizes(connection_id: str) -> None:
    script = Path(__file__).resolve().parents[2] / "scripts/airbyte_resources.py"
    subprocess.run([sys.executable, str(script), connection_id], check=True, timeout=120)


def deploy(
    manifest: str, requested: InstanceResources, defaults: InstanceResources, *, submit: bool, connection_id: str | None
) -> None:
    if submit:
        create(render_resources(manifest, requested, defaults, cron=False))
        return
    document = yaml.safe_load(manifest)
    metadata = document["metadata"]
    job = suspension.cronworkflow(metadata["namespace"], metadata["name"])
    live = [job] if job is not None else predecessors(document)
    clear = (
        connection_id is not None
        and not requested.over(defaults).has_airbyte_sizes()
        and any(map(manages_airbyte_sizes, live))
    )
    rendered = render_resources(manifest, requested, defaults, cron=True, managed=clear)
    if job is None and any(map(suspension.paused_by_operator, live)):
        # INVARIANT: a create, not an apply. An apply records the suspend in the
        # last-applied configuration, and the next apply removes it.
        paused = yaml.safe_load(rendered)
        paused["spec"]["suspend"] = True
        create(yaml.safe_dump(paused, sort_keys=False))
    else:
        apply(rendered)
    if clear and connection_id is not None:
        clear_airbyte_sizes(connection_id)


def deploy_schedule(
    connection: pymysql.Connection,
    tenant: bytes,
    connector: str,
    source_id: str,
    manifest: str,
    requested: InstanceResources,
    defaults: InstanceResources,
    connection_id: str | None,
) -> None:
    document = yaml.safe_load(manifest)
    metadata = document["metadata"]
    job = suspension.cronworkflow(metadata["namespace"], metadata["name"])
    live = [job] if job is not None else predecessors(document)
    clear = (
        connection_id is not None
        and not requested.over(defaults).has_airbyte_sizes()
        and any(map(manages_airbyte_sizes, live))
    )
    rendered = yaml.safe_load(render_resources(manifest, requested, defaults, cron=True, managed=clear))
    if job is None:
        for earlier in live:
            suspension.remember_legacy(connection, tenant, connector, source_id, earlier)
        state = suspension.read(connection, tenant, connector, source_id)
        rendered["spec"]["suspend"] = state.effective
        rendered["metadata"]["annotations"].update({suspension.MANAGED: "true", suspension.CHOICE: state.choice})
        create(yaml.safe_dump(rendered, sort_keys=False))
    else:
        suspension.sync(connection, tenant, connector, source_id, job, rendered)
    if clear and connection_id is not None:
        clear_airbyte_sizes(connection_id)


def locked_apply(
    connection: pymysql.Connection,
    tenant: bytes,
    connector: str,
    source_id: str,
    manifest: str,
    defaults: InstanceResources,
    *,
    submit: bool,
    connection_id: str | None,
    catalog_generation: str | None = None,
    parent_session: str | None = None,
) -> bool:
    # INVARIANT: the instance lock comes before the cutover lock, as under the
    # lease of a run, which holds the instance lock for the whole run.
    with (
        instance_lock(connection, tenant, connector, source_id, parent_session),
        cutover_lock(connection),
        connection.cursor() as cursor,
    ):
        if submit and suspension.read(connection, tenant, connector, source_id).blocks_runs:
            return False
        cursor.execute(
            "SELECT connector, source_id, revision, "
            "CASE WHEN OCTET_LENGTH(crons) <= 4096 THEN crons ELSE NULL END, "
            "CASE WHEN OCTET_LENGTH(resources) > 1024 THEN 'null' ELSE resources END "
            "FROM connector_schedule_requests_v3 "
            "WHERE insight_tenant_id = %s AND connector = %s AND source_id = %s",
            (tenant, connector, source_id),
        )
        rows = cursor.fetchall()
        entries = [dict(connector=c, source_id=s, revision=r, crons=json.loads(raw)) for c, s, r, raw, _ in rows]
        schedules = validate_response({"version": 1, "schedules": entries})
        requested = InstanceResources.model_validate_json(rows[0][4] or "{}") if schedules else InstanceResources()

        if submit:
            deploy(manifest, requested, defaults, submit=True, connection_id=connection_id)
        else:
            if catalog_generation:
                suspension.mark_catalog_ready(connection, tenant, connector, source_id, catalog_generation)
            rendered = render_schedule(manifest, schedules[0].crons if schedules else ())
            deploy_schedule(connection, tenant, connector, source_id, rendered, requested, defaults, connection_id)
        return True


def run(
    env: Mapping[str, str],
    connector: str,
    source_id: str,
    manifest: str,
    *,
    submit: bool = False,
    connection_id: str | None = None,
    catalog_generation: str | None = None,
) -> bool:
    defaults = InstanceResources.model_validate_json(env.get("CONNECTOR_RESOURCE_DEFAULTS") or "{}")
    if not any(key.startswith("CONNECTOR_SCHEDULES_DB_") for key in env):
        deploy(manifest, InstanceResources(), defaults, submit=submit, connection_id=connection_id)
        return True
    tenant = install_tenant(env)
    with connect(env, lock_timeout_secs=LOCK_TIMEOUT_SECS) as connection:
        return locked_apply(
            connection,
            tenant,
            connector,
            source_id,
            manifest,
            defaults,
            submit=submit,
            connection_id=connection_id,
            catalog_generation=catalog_generation,
            parent_session=env.get(PARENT_SESSION_ENV),
        )


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--connector", required=True)
    parser.add_argument("--source-id", required=True)
    parser.add_argument("--create", action="store_true")
    parser.add_argument("--connection-id")
    parser.add_argument("--catalog-generation")
    args = parser.parse_args()
    try:
        applied = run(
            os.environ,
            args.connector,
            args.source_id,
            sys.stdin.read(),
            submit=args.create,
            connection_id=args.connection_id,
            catalog_generation=args.catalog_generation,
        )
    except Exception as error:
        reason = str(error) if isinstance(error, ScheduleReadError) else type(error).__name__
        print(f"schedule apply failed: {reason}", file=sys.stderr)
        return 1
    return 0 if applied else 3


if __name__ == "__main__":
    sys.exit(main())
