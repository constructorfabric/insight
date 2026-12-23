"""The late-row pass of the tenant delete sees every row that another connection committed (#4697).

The delete reads MariaDB with autocommit off, so a read keeps its REPEATABLE READ snapshot.
A held job of the tenant can commit a row after one late-row pass and before the next.
"""

from __future__ import annotations

import sys
import uuid
from collections.abc import Iterator, Sequence
from pathlib import Path

import pytest
from insight_datapath import mariadb
from insight_datapath.instance import InstanceConfig

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "src/ingestion/scripts"))

import tenant_delete  # type: ignore[import-not-found]
from tenant_delete_plan import (  # type: ignore[import-not-found]
    Action,
    Line,
    Server,
    Step,
)

TENANT = 1


class NoClickHouse:
    def counts(self, steps: Sequence[Step]) -> dict[Step, int]:
        return dict.fromkeys(steps, 0)

    def run(self, step: Step) -> None:
        raise AssertionError(f"no ClickHouse step expected: {step}")


@pytest.fixture
def probe(instance_cfg: InstanceConfig) -> Iterator[str]:
    database = instance_cfg.mariadb_database
    table = f"tenant_delete_probe_{uuid.uuid4().hex[:8]}"
    mariadb.query(instance_cfg, f"CREATE TABLE `{database}`.`{table}` (tenant INT NOT NULL)")
    try:
        yield f"{database}.{table}"
    finally:
        mariadb.query(instance_cfg, f"DROP TABLE IF EXISTS `{database}`.`{table}`")


@pytest.fixture
def delete_connection(
    instance_cfg: InstanceConfig, monkeypatch: pytest.MonkeyPatch
) -> Iterator[tenant_delete.MariaDB]:
    monkeypatch.setenv("MARIADB_HOST", instance_cfg.mariadb_host)
    monkeypatch.setenv("MARIADB_PORT", str(instance_cfg.mariadb_port))
    monkeypatch.setenv("MARIADB_USER", instance_cfg.mariadb_user)
    monkeypatch.setenv("MARIADB_PASSWORD", instance_cfg.mariadb_password)
    maria = tenant_delete.MariaDB()
    try:
        yield maria
    finally:
        maria.connection.close()


def _write_row(cfg: InstanceConfig, relation: str) -> None:
    """A worker of the tenant commits a row on its own connection."""
    database, _, table = relation.partition(".")
    mariadb.query(cfg, f"INSERT INTO `{database}`.`{table}` (tenant) VALUES (%s)", (TENANT,))


def test_a_row_committed_between_two_late_passes_is_deleted(
    instance_cfg: InstanceConfig, probe: str, delete_connection: tenant_delete.MariaDB
) -> None:
    lines = [Line(Step(Server.MARIADB, probe, Action.DELETE, f"tenant = {TENANT}"), 0)]

    _write_row(instance_cfg, probe)
    first = tenant_delete._delete_late(NoClickHouse(), delete_connection, [], lines)
    _write_row(instance_cfg, probe)
    second = tenant_delete._delete_late(NoClickHouse(), delete_connection, [], lines)

    assert list(first.values()) == [1]
    assert list(second.values()) == [1], "the second pass read the snapshot of the first"
    database, _, table = probe.partition(".")
    assert mariadb.query(instance_cfg, f"SELECT COUNT(*) FROM `{database}`.`{table}`")[0][0] == 0
