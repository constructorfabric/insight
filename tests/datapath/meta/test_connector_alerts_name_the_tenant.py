"""The connector alerts fire per tenant, and name the tenant.

Two tenants run the same connector with the same source id. The rules run against
the instance's ClickHouse, so a row of one tenant can never hide or raise an alert
of the other.
"""

from __future__ import annotations

from collections.abc import Iterator
from datetime import UTC, datetime, timedelta
from pathlib import Path
from typing import Any

import pytest
import yaml
from insight_datapath import clickhouse as ch
from insight_datapath.instance import InstanceConfig

REPO_ROOT = Path(__file__).resolve().parents[3]
GRAFANA_VALUES = REPO_ROOT / "deploy/gitops/system/grafana/values.yaml"

CONNECTOR = "tenant-probe"
BRONZE_DATABASE = "bronze_tenant_probe"
SOURCE = "probe-source"
CURRENT_TENANT = "tenant-current"
STALE_TENANT = "tenant-stale"
TICK = "tenant-probe-tick"

#: The threshold refId C of each rule applies to the value column of refId A.
STALE_HOURS_LIMIT = 26


def _rule(uid: str) -> dict[str, Any]:
    values = yaml.safe_load(GRAFANA_VALUES.read_text(encoding="utf-8"))
    for group in values["alerting"]["rules.yaml"]["groups"]:
        for rule in group["rules"]:
            if rule["uid"] == uid:
                return rule
    raise AssertionError(f"no rule {uid} in {GRAFANA_VALUES}")


def _rows(cfg: InstanceConfig, uid: str) -> list[dict[str, Any]]:
    sql = _rule(uid)["data"][0]["model"]["rawSql"]
    with ch.client(cfg) as connection:
        result = connection.query(sql)
    rows = [dict(zip(result.column_names, row, strict=True)) for row in result.result_rows]
    return [row for row in rows if row["connector"] == CONNECTOR]


def _event(
    event: str, ts: datetime, *, tenant: str = "", status: str = "", job_id: str = ""
) -> dict[str, Any]:
    return {
        "ts": ts,
        "tick_id": TICK,
        "job_id": job_id,
        "connector": CONNECTOR if tenant else "",
        "insight_tenant_id": tenant,
        "source_id": SOURCE if tenant else "",
        "event": event,
        "status": status,
        "job_updated_at": ts if job_id else None,
    }


def _insert(cfg: InstanceConfig, table: str, rows: list[dict[str, Any]]) -> None:
    columns = list(rows[0])
    with ch.client(cfg) as connection:
        connection.insert(table, [[row[c] for c in columns] for row in rows], column_names=columns)


def _clear(cfg: InstanceConfig) -> None:
    ch.execute(cfg, f"DROP DATABASE IF EXISTS {BRONZE_DATABASE}")
    ch.execute(
        cfg,
        "ALTER TABLE ingestion_history.sync_events DELETE "
        f"WHERE tick_id = {ch.literal(TICK)} OR connector = {ch.literal(CONNECTOR)} "
        "SETTINGS mutations_sync = 2",
    )


@pytest.fixture
def now() -> datetime:
    return datetime.now(UTC).replace(microsecond=0)


@pytest.fixture
def two_tenants(
    instance_cfg: InstanceConfig, warehouse_schema: int, now: datetime
) -> Iterator[None]:
    """Both tenants configured in the newest sweep; only one landed rows in the last 26 h.

    The current tenant's Bronze rows carry the tenant in uppercase: the platform
    compares a Bronze tenant lowercased, so the rule must too.
    """
    _clear(instance_cfg)
    ch.execute(instance_cfg, f"CREATE DATABASE {BRONZE_DATABASE}")
    ch.execute(
        instance_cfg,
        f"CREATE TABLE {BRONZE_DATABASE}.events ("
        "unique_key String, insight_tenant_id Nullable(String), "
        "insight_source_id Nullable(String), _airbyte_extracted_at DateTime64(3, 'UTC')"
        ") ENGINE = MergeTree ORDER BY unique_key",
    )
    _insert(
        instance_cfg,
        f"{BRONZE_DATABASE}.events",
        [
            {
                "unique_key": f"{tenant}-{SOURCE}-1",
                "insight_tenant_id": bronze_tenant,
                "insight_source_id": SOURCE,
                "_airbyte_extracted_at": extracted,
            }
            for tenant, bronze_tenant, extracted in (
                (CURRENT_TENANT, CURRENT_TENANT.upper(), now - timedelta(hours=1)),
                (STALE_TENANT, STALE_TENANT, now - timedelta(hours=30)),
            )
        ],
    )

    configured_since = now - timedelta(days=40)
    _insert(
        instance_cfg,
        "ingestion_history.sync_events",
        [
            _event("connector.configured", configured_since, tenant=CURRENT_TENANT),
            _event("connector.configured", configured_since, tenant=STALE_TENANT),
            _event(
                "sync.completed",
                now - timedelta(hours=3),
                tenant=CURRENT_TENANT,
                status="failed",
                job_id="11",
            ),
            _event(
                "sync.completed",
                now - timedelta(hours=1),
                tenant=CURRENT_TENANT,
                status="succeeded",
                job_id="12",
            ),
            _event(
                "sync.completed",
                now - timedelta(hours=3),
                tenant=STALE_TENANT,
                status="succeeded",
                job_id="11",
            ),
            _event(
                "sync.completed",
                now - timedelta(hours=1),
                tenant=STALE_TENANT,
                status="failed",
                job_id="12",
            ),
            _event("sweep.completed", now),
        ],
    )
    yield
    _clear(instance_cfg)


@pytest.mark.usefixtures("two_tenants")
def test_the_stale_alert_fires_for_the_stale_tenant_alone(instance_cfg: InstanceConfig) -> None:
    """The current tenant's fresh rows under the same connector and source id do not
    hide the stale tenant, and the stale tenant does not raise an alert for it. The
    uppercase Bronze tenant still counts as the current tenant."""
    rows = _rows(instance_cfg, "insight-connector-stale")

    firing = [row for row in rows if row["stale_hours"] > STALE_HOURS_LIMIT]

    assert [(r["insight_tenant_id"], r["source_id"]) for r in firing] == [(STALE_TENANT, SOURCE)], (
        rows
    )
    assert {r["insight_tenant_id"] for r in rows} == {CURRENT_TENANT, STALE_TENANT}, rows


@pytest.mark.usefixtures("two_tenants")
@pytest.mark.parametrize(
    ("suffix", "live"),
    [
        ("__tenant_copy", False),
        ("__tenant_backup", False),
        ("__tenant_backup_1", False),
        ("__tenant_backup_events", True),
        ("__tenant_copy_log", True),
        ("__daily_backup", True),
    ],
)
def test_only_fresh_rows_in_live_streams_clear_the_stale_alert(
    instance_cfg: InstanceConfig, now: datetime, suffix: str, live: bool
) -> None:
    table = f"{BRONZE_DATABASE}.events{suffix}"
    ch.execute(instance_cfg, f"CREATE TABLE {table} AS {BRONZE_DATABASE}.events")
    _insert(
        instance_cfg,
        table,
        [
            {
                "unique_key": f"{STALE_TENANT}-{SOURCE}-1",
                "insight_tenant_id": STALE_TENANT,
                "insight_source_id": SOURCE,
                "_airbyte_extracted_at": now - timedelta(hours=1),
            }
        ],
    )

    rows = _rows(instance_cfg, "insight-connector-stale")
    firing = [row for row in rows if row["stale_hours"] > STALE_HOURS_LIMIT]
    assert {row["insight_tenant_id"] for row in rows} == {CURRENT_TENANT, STALE_TENANT}, rows
    expected = [] if live else [(STALE_TENANT, SOURCE)]
    assert [(r["insight_tenant_id"], r["source_id"]) for r in firing] == expected, rows


@pytest.mark.usefixtures("two_tenants")
def test_the_sync_failed_alert_fires_for_the_failed_tenant_alone(
    instance_cfg: InstanceConfig,
) -> None:
    """Each tenant's newest job decides its own row: an older failure of one tenant
    and a newer failure of the other never cross."""
    rows = _rows(instance_cfg, "insight-connector-sync-failed")

    firing = [row for row in rows if row["failed"] > 0]

    assert [(r["insight_tenant_id"], r["source_id"]) for r in firing] == [(STALE_TENANT, SOURCE)], (
        rows
    )
    assert {r["insight_tenant_id"] for r in rows} == {CURRENT_TENANT, STALE_TENANT}, rows


@pytest.mark.parametrize("uid", ["insight-connector-stale", "insight-connector-sync-failed"])
def test_the_alert_summary_names_the_tenant_and_the_source(uid: str) -> None:
    summary = _rule(uid)["annotations"]["summary"]

    assert "$labels.insight_tenant_id" in summary, f"should name the tenant in the summary of {uid}"
    assert "$labels.source_id" in summary, f"should name the source in the summary of {uid}"
