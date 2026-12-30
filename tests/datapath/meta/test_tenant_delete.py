"""The tenant delete removes every row and job of one suspended tenant and none of another tenant (#4390, #4481, #4697).

Tenants A and B get one row in every ClickHouse and MariaDB table that holds tenant rows,
the insight-v3-core tables included, and the insight-v3-core BullMQ jobs in Redis. The chart of the test install has both tenants, and
only the deleted one is suspended. The delete runs as an operator runs it:
`tenant_delete.py` in a process.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import threading
import time
import uuid
from collections.abc import Iterator, Mapping, Sequence
from dataclasses import dataclass, field
from pathlib import Path

import pytest
from insight_datapath import clickhouse as ch
from insight_datapath import mariadb, v3_jobs
from insight_datapath import tenant_rows as tr
from insight_datapath import tenant_stores as ts
from insight_datapath.ch_seeder import CHSeeder
from insight_datapath.dbt_runner import DbtRunner
from insight_datapath.instance import InstanceConfig
from insight_datapath.reset import clear

SCRIPT = Path(__file__).resolve().parents[3] / "src/ingestion/scripts/tenant_delete.py"
EXIT_REFUSED = 2


def _tool(
    cfg: InstanceConfig,
    tenant: uuid.UUID,
    *,
    known: Sequence[uuid.UUID],
    suspended: Sequence[uuid.UUID],
    apply: bool,
) -> subprocess.CompletedProcess[str]:
    env = {
        **os.environ,
        "INSIGHT_TENANTS": json.dumps([str(t) for t in known]),
        "INSIGHT_SUSPENDED_TENANTS": json.dumps([str(t) for t in suspended]),
        "CLICKHOUSE_URL": f"http://{cfg.ch_host}:{cfg.ch_http_port}",
        "CLICKHOUSE_USER": cfg.ch_user,
        "CLICKHOUSE_PASSWORD": cfg.ch_password,
        "CLICKHOUSE_CLUSTER_MODE": "false",
        "MARIADB_HOST": cfg.mariadb_host,
        "MARIADB_PORT": str(cfg.mariadb_port),
        "MARIADB_USER": cfg.mariadb_user,
        "MARIADB_PASSWORD": cfg.mariadb_password,
        "V3_ALERTS_REDIS_URL": v3_jobs.url(cfg),
        "V3_SCORING_REDIS_URL": v3_jobs.url(cfg),
    }
    args = [sys.executable, str(SCRIPT), "--tenant", str(tenant), *(["--apply"] if apply else [])]
    return subprocess.run(args, env=env, capture_output=True, text=True, timeout=1800, check=False)


def _delete(
    cfg: InstanceConfig, tenant: uuid.UUID, known: Sequence[uuid.UUID], *, apply: bool
) -> dict[str, int]:
    """Run the delete for a chart with the `known` tenants, `tenant` suspended. Rows per relation in the report."""
    done = _tool(cfg, tenant, known=known, suspended=[tenant], apply=apply)
    assert done.returncode == 0, f"exit {done.returncode}\n{done.stdout}\n{done.stderr}"
    return _report_rows(done.stdout)


def _report_rows(report: str) -> dict[str, int]:
    rows: dict[str, int] = {}
    for line in report.splitlines()[1:]:
        parts = line.split()
        if len(parts) == 4 and parts[0] in ("clickhouse", "mariadb"):
            rows[f"{parts[0]}:{parts[1]}"] = int(parts[3])
    return rows


def _totals(report: str) -> dict[str, int]:
    found: dict[str, int] = {}
    for line in report.splitlines():
        server, _, rest = line.partition(": ")
        if server in ("clickhouse", "mariadb") and "relations checked" in rest:
            found[server] = int(rest.split(", ")[1].split()[0])
    return found


@dataclass(frozen=True)
class Counts:
    tenant_a: Mapping[str, int]
    tenant_b: Mapping[str, int]
    whole: Mapping[str, int]


@dataclass(frozen=True)
class Seeded:
    tenant_a: uuid.UUID
    tenant_b: uuid.UUID
    clickhouse: Sequence[tr.TenantTable]
    mariadb: Sequence[tr.TenantTable]
    before: Counts
    #: The dataset table that the insight-v3-core registry names for each tenant. It holds rows of that tenant only.
    owned: Mapping[uuid.UUID, str] = field(default_factory=dict)


def _count(
    cfg: InstanceConfig,
    ch_tables: Sequence[tr.TenantTable],
    maria_tables: Sequence[tr.TenantTable],
    tenant_a: uuid.UUID,
    tenant_b: uuid.UUID,
) -> Counts:
    """Rows of A, of B and of every tenant: one scan per table. A MariaDB child counts in `whole` only."""
    tenants = (tenant_a, tenant_b)
    with ch.client(cfg) as client:
        rows = {
            f"clickhouse:{table.name}": tr.clickhouse_rows(client, table, tenants)
            for table in ch_tables
        }
    with mariadb.connection(cfg) as connection:
        rows.update(
            {
                f"mariadb:{table.name}": tr.mariadb_rows(connection, table, tenants)
                for table in maria_tables
            }
        )

    return Counts(
        tenant_a={
            name: found.of_tenant[tenant_a] for name, found in rows.items() if found.of_tenant
        },
        tenant_b={
            name: found.of_tenant[tenant_b] for name, found in rows.items() if found.of_tenant
        },
        whole={name: found.whole for name, found in rows.items()},
    )


def _counts(cfg: InstanceConfig, seeded: Seeded) -> Counts:
    return _count(cfg, seeded.clickhouse, seeded.mariadb, seeded.tenant_a, seeded.tenant_b)


def _remove(
    cfg: InstanceConfig,
    ch_tables: Sequence[tr.TenantTable],
    maria_tables: Sequence[tr.TenantTable],
    tenants: Sequence[uuid.UUID],
    seed: tr.MariaSeed,
) -> None:
    """Delete the rows of A and B without the tool: a tool failure fails a test, not the teardown."""
    with ch.client(cfg) as client:
        for table in ch_tables:
            tr.delete_clickhouse_rows(client, table, tenants)
    with mariadb.connection(cfg) as connection:
        for table in reversed(maria_tables):
            tr.delete_mariadb_rows(connection, table, tenants, seed)


def _create_dataset_table(cfg: InstanceConfig, prefix: str) -> str:
    """A dataset table in the shape insight-v3-core creates (`store/dataset_tables.rs`)."""
    name = f"{prefix}_{uuid.uuid4().hex[:8]}"
    ch.execute(
        cfg,
        f"CREATE TABLE insight_datasets.`{name}` (insight_tenant_id UUID, id UUID, table_name String, "
        "raw_data String, received_at DateTime64(3, 'UTC')) "
        "ENGINE = MergeTree ORDER BY (insight_tenant_id, table_name, received_at, id)",
    )
    return name


def _dataset_table_exists(cfg: InstanceConfig, name: str) -> bool:
    found = ch.query(cfg, f"EXISTS TABLE insight_datasets.`{name}`")
    return int(found[0][0]) == 1


def _own_dataset_table(
    cfg: InstanceConfig, registry: tr.TenantTable, tenant: uuid.UUID, seed: tr.MariaSeed
) -> str:
    """A table with one row of the tenant, named by the registry row of the tenant, as v3 provisions it."""
    name = _create_dataset_table(cfg, "ds_owned")
    ch.execute(
        cfg,
        f"INSERT INTO insight_datasets.`{name}` (insight_tenant_id, id, table_name, raw_data, received_at) "
        f"SELECT toUUID({ch.literal(str(tenant))}), generateUUIDv4(), 'owned', '{{}}', now()",
    )
    row = seed.rows[(registry.name, tenant)]
    mariadb.query(
        cfg,
        f"UPDATE `{registry.database}`.`{registry.table}` SET physical_table = %s "
        "WHERE insight_tenant_id = %s AND name = %s",
        (name, tenant.bytes, row["name"]),
    )
    return name


@pytest.fixture(scope="module")
def dataset_table(instance_cfg: InstanceConfig) -> Iterator[str]:
    """A dataset table that no registry row names: the delete only deletes the rows of the tenant."""
    name = _create_dataset_table(instance_cfg, "ds_tenant_delete")
    try:
        yield f"insight_datasets.{name}"
    finally:
        ch.execute(instance_cfg, f"DROP TABLE IF EXISTS insight_datasets.`{name}`")


@pytest.fixture(scope="module")
def seeded(
    instance_cfg: InstanceConfig, dbt_runner: DbtRunner, ch_seeder: CHSeeder, dataset_table: str
) -> Iterator[Seeded]:
    """One row of A and one of B in every tenant table, after a dbt build of every model."""
    clear(instance_cfg, ch_seeder.ledger.drain())
    catalogue = ts.load()
    tenant_a = uuid.uuid4()
    tenant_b = uuid.uuid4()
    ch_tables = tr.clickhouse_tenant_tables(instance_cfg, catalogue)
    with mariadb.connection(instance_cfg) as connection:
        maria_tables = tr.parents_first(
            connection, tr.mariadb_tenant_tables(instance_cfg, catalogue)
        )
    start = _count(instance_cfg, ch_tables, maria_tables, tenant_a, tenant_b).whole

    registry = next(
        table
        for table in maria_tables
        if table.database == "insight_v3" and table.table == "datasets"
    )

    seed = tr.MariaSeed()
    owned: dict[uuid.UUID, str] = {}
    try:
        with ch.client(instance_cfg) as client, mariadb.connection(instance_cfg) as connection:
            for tenant in (tenant_a, tenant_b):
                for table in ch_tables:
                    tr.insert_clickhouse_row(client, table, tenant)
                for table in maria_tables:
                    tr.insert_mariadb_row(connection, table, tenant, seed)
                owned[tenant] = _own_dataset_table(instance_cfg, registry, tenant, seed)

        before = _count(instance_cfg, ch_tables, maria_tables, tenant_a, tenant_b)
        yield Seeded(tenant_a, tenant_b, ch_tables, maria_tables, before, owned)
    finally:
        _remove(instance_cfg, ch_tables, maria_tables, (tenant_a, tenant_b), seed)
        for name in owned.values():
            ch.execute(instance_cfg, f"DROP TABLE IF EXISTS insight_datasets.`{name}`")
    left = _count(instance_cfg, ch_tables, maria_tables, tenant_a, tenant_b).whole
    assert left == start, "the test left rows behind"


@pytest.fixture(scope="module")
def queued(instance_cfg: InstanceConfig, seeded: Seeded) -> Iterator[dict[str, frozenset[str]]]:
    """The same alert check, notifications and nightly run for A and B. The ids of each queue before the delete."""
    v3_jobs.clear(instance_cfg)
    try:
        for tenant in (seeded.tenant_a, seeded.tenant_b):
            v3_jobs.seed(instance_cfg, tenant)
        yield v3_jobs.state(instance_cfg)
    finally:
        v3_jobs.clear(instance_cfg)


@pytest.fixture(scope="module")
def held(instance_cfg: InstanceConfig, seeded: Seeded, queued: dict[str, frozenset[str]]) -> str:
    """A notification of A that a worker holds when the delete starts."""
    return v3_jobs.hold(instance_cfg, seeded.tenant_a)


@pytest.fixture(scope="module")
def dry_run_report(
    instance_cfg: InstanceConfig, seeded: Seeded, queued: dict[str, frozenset[str]], held: str
) -> str:
    done = _tool(
        instance_cfg,
        seeded.tenant_a,
        known=[seeded.tenant_a, seeded.tenant_b],
        suspended=[seeded.tenant_a],
        apply=False,
    )
    assert done.returncode == 0, f"exit {done.returncode}\n{done.stdout}\n{done.stderr}"
    return done.stdout


@pytest.fixture(scope="module")
def dry_run(dry_run_report: str) -> dict[str, int]:
    return _report_rows(dry_run_report)


@dataclass
class HeldJob:
    """A worker that holds a job of the tenant during the delete, writes rows of the tenant, then ends the job."""

    cfg: InstanceConfig
    tenant: uuid.UUID
    job: str
    #: The tables the job writes, parents first.
    writes: Sequence[tr.TenantTable]
    done: threading.Event = field(default_factory=threading.Event)
    released: threading.Event = field(default_factory=threading.Event)
    error: BaseException | None = None

    def run(self) -> None:
        try:
            self._run()
        except BaseException as error:
            self.error = error

    def _run(self) -> None:
        while not self.done.is_set():
            if set().union(*v3_jobs.of_tenant(v3_jobs.state(self.cfg), self.tenant).values()) == {
                self.job
            }:
                seed = tr.MariaSeed()
                with mariadb.connection(self.cfg) as connection:
                    for table in self.writes:
                        tr.insert_mariadb_row(connection, table, self.tenant, seed)
                v3_jobs.let_go(self.cfg, self.job)
                self.released.set()
                return
            time.sleep(0.5)


@pytest.fixture(scope="module")
def applied_report(
    instance_cfg: InstanceConfig, seeded: Seeded, dry_run: dict[str, int], held: str
) -> str:
    v3_tables = [table for table in seeded.mariadb if table.database == "insight_v3"]
    holder = HeldJob(instance_cfg, seeded.tenant_a, held, v3_tables)
    worker = threading.Thread(target=holder.run)
    worker.start()
    try:
        run = _tool(
            instance_cfg,
            seeded.tenant_a,
            known=[seeded.tenant_a, seeded.tenant_b],
            suspended=[seeded.tenant_a],
            apply=True,
        )
    finally:
        holder.done.set()
        worker.join()
    assert holder.error is None, f"the held job failed: {holder.error!r}"
    assert run.returncode == 0, f"exit {run.returncode}\n{run.stdout}\n{run.stderr}"
    assert holder.released.is_set(), "the delete did not wait for the held job"
    return run.stdout


@pytest.fixture(scope="module")
def applied(applied_report: str) -> dict[str, int]:
    return _report_rows(applied_report)


def test_every_tenant_table_got_a_row_of_each_tenant(seeded: Seeded, dataset_table: str) -> None:
    assert seeded.clickhouse and seeded.mariadb
    assert dataset_table in {table.name for table in seeded.clickhouse}
    assert any(table.database == "insight_v3" for table in seeded.mariadb), (
        "no insight-v3-core table"
    )
    empty = [
        name
        for name, count in {**seeded.before.tenant_a, **seeded.before.tenant_b}.items()
        if count < 1
    ]
    assert not empty, f"seeding missed: {empty}"


def test_the_dry_run_counts_the_rows_of_the_tenant_in_every_tenant_table(
    seeded: Seeded, dry_run: dict[str, int]
) -> None:
    expected = dict(seeded.before.tenant_a)
    expected.update(
        {f"mariadb:{table.name}": 1 for table in seeded.mariadb if table.column is None}
    )

    wrong = {
        name: (dry_run.get(name), count)
        for name, count in expected.items()
        if dry_run.get(name) != count
    }

    assert not wrong, f"relation: (reported, rows of tenant A): {wrong}"


def test_the_dry_run_changes_nothing(
    instance_cfg: InstanceConfig, seeded: Seeded, dry_run: dict[str, int]
) -> None:
    assert _counts(instance_cfg, seeded) == seeded.before


def test_every_queue_got_the_jobs_of_each_tenant(
    seeded: Seeded, queued: dict[str, frozenset[str]]
) -> None:
    for tenant in (seeded.tenant_a, seeded.tenant_b):
        empty = [queue for queue, ids in v3_jobs.of_tenant(queued, tenant).items() if not ids]
        assert not empty, f"seeding missed the queues {empty} of {tenant}"


def test_the_dry_run_lists_every_job_of_the_tenant_and_changes_no_job(
    instance_cfg: InstanceConfig,
    seeded: Seeded,
    queued: dict[str, frozenset[str]],
    dry_run_report: str,
) -> None:
    listed = {
        line.split()[-1] for line in dry_run_report.splitlines() if line.startswith("redis  ")
    }

    expected = set().union(*v3_jobs.of_tenant(queued, seeded.tenant_a).values())
    assert listed == expected
    assert v3_jobs.state(instance_cfg) == queued


def test_apply_removes_every_job_of_the_tenant_and_keeps_those_of_another(
    instance_cfg: InstanceConfig,
    seeded: Seeded,
    queued: dict[str, frozenset[str]],
    held: str,
    applied_report: str,
) -> None:
    after = v3_jobs.state(instance_cfg)

    assert not any(v3_jobs.of_tenant(after, seeded.tenant_a).values()), after
    assert v3_jobs.of_tenant(after, seeded.tenant_b) == v3_jobs.of_tenant(queued, seeded.tenant_b)
    assert f"insight-v3-alerts-deliver  job  {held}" in applied_report, applied_report
    assert (
        "Rows of the tenant that arrived while the delete removed the jobs, deleted:"
        in applied_report
    )


def test_apply_deletes_every_row_of_the_tenant(
    instance_cfg: InstanceConfig, seeded: Seeded, applied: dict[str, int]
) -> None:
    left = {name: count for name, count in _counts(instance_cfg, seeded).tenant_a.items() if count}

    assert not left, f"rows of tenant A left: {left}"


def test_apply_leaves_every_row_of_another_tenant(
    instance_cfg: InstanceConfig, seeded: Seeded, applied: dict[str, int]
) -> None:
    after = _counts(instance_cfg, seeded)

    assert after.tenant_b == seeded.before.tenant_b
    children = {f"mariadb:{table.name}" for table in seeded.mariadb if table.column is None}
    expected = {
        name: count - (1 if name in children else seeded.before.tenant_a[name])
        for name, count in seeded.before.whole.items()
    }
    changed = {
        name: (after.whole[name], count)
        for name, count in expected.items()
        if after.whole[name] != count
    }
    assert not changed, f"relation: (rows after, expected): {changed}"


def test_apply_drops_the_dataset_tables_of_the_tenant_and_keeps_those_of_another(
    instance_cfg: InstanceConfig, seeded: Seeded, applied: dict[str, int]
) -> None:
    mine = seeded.owned[seeded.tenant_a]
    other = seeded.owned[seeded.tenant_b]

    assert applied.get(f"clickhouse:insight_datasets.{mine}") == 1, applied
    assert not _dataset_table_exists(instance_cfg, mine)
    assert _dataset_table_exists(instance_cfg, other)
    assert int(ch.query(instance_cfg, f"SELECT count() FROM insight_datasets.`{other}`")[0][0]) == 1


def test_a_second_apply_deletes_nothing(
    instance_cfg: InstanceConfig, seeded: Seeded, applied: dict[str, int]
) -> None:
    done = _tool(
        instance_cfg,
        seeded.tenant_a,
        known=[seeded.tenant_a, seeded.tenant_b],
        suspended=[seeded.tenant_a],
        apply=True,
    )

    assert done.returncode == 0, done.stderr
    assert _totals(done.stdout) == {"clickhouse": 0, "mariadb": 0}, done.stdout


@pytest.mark.parametrize(
    ("chart", "message"),
    [
        pytest.param("not-suspended", "is not suspended", id="not-suspended"),
        pytest.param("unknown", "is not in the chart", id="unknown-tenant"),
        pytest.param("other-suspended", "is not suspended", id="other-tenant-suspended"),
    ],
)
def test_the_delete_refuses_a_tenant_the_chart_does_not_allow_and_changes_nothing(
    instance_cfg: InstanceConfig,
    seeded: Seeded,
    queued: dict[str, frozenset[str]],
    chart: str,
    message: str,
) -> None:
    tenant_a, tenant_b = seeded.tenant_a, seeded.tenant_b
    known, suspended = {
        "not-suspended": ([tenant_a], []),
        "unknown": ([tenant_b], [tenant_b]),
        "other-suspended": ([tenant_a, tenant_b], [tenant_b]),
    }[chart]
    v3_jobs.seed(instance_cfg, tenant_a)
    before = _counts(instance_cfg, seeded)
    jobs = v3_jobs.state(instance_cfg)
    assert all(v3_jobs.of_tenant(jobs, tenant_a).values()), f"seeding missed jobs of A: {jobs}"

    done = _tool(instance_cfg, tenant_a, known=known, suspended=suspended, apply=True)

    assert done.returncode == EXIT_REFUSED, f"{done.stdout}\n{done.stderr}"
    assert message in done.stderr
    assert _counts(instance_cfg, seeded) == before
    assert v3_jobs.state(instance_cfg) == jobs


@pytest.fixture
def blocker_rows(instance_cfg: InstanceConfig) -> Iterator[str]:
    """A relation with no tenant column that holds a row: catalogued as a blocker."""
    table = f"blocker_probe_{uuid.uuid4().hex[:8]}"
    ch.execute(instance_cfg, "CREATE DATABASE IF NOT EXISTS presentation")
    ch.execute(
        instance_cfg,
        f"CREATE TABLE presentation.`{table}` (id UInt64) ENGINE = MergeTree ORDER BY id",
    )
    try:
        ch.execute(instance_cfg, f"INSERT INTO presentation.`{table}` VALUES (1)")
        yield f"presentation.{table}"
    finally:
        ch.execute(instance_cfg, f"DROP TABLE IF EXISTS presentation.`{table}`")


def test_the_delete_keeps_and_names_rows_with_no_tenant_column(
    instance_cfg: InstanceConfig, seeded: Seeded, blocker_rows: str
) -> None:
    done = _tool(
        instance_cfg,
        seeded.tenant_a,
        known=[seeded.tenant_a],
        suspended=[seeded.tenant_a],
        apply=True,
    )

    assert done.returncode == 0, f"{done.stdout}\n{done.stderr}"
    assert f"{blocker_rows}: 1 rows" in done.stdout
    assert ch.query(instance_cfg, f"SELECT count() FROM {blocker_rows}")[0][0] == 1


def test_a_multi_tenant_delete_refuses_rows_it_cannot_separate_and_changes_nothing(
    instance_cfg: InstanceConfig, seeded: Seeded, blocker_rows: str
) -> None:
    before = _counts(instance_cfg, seeded)

    done = _tool(
        instance_cfg,
        seeded.tenant_a,
        known=[seeded.tenant_a, seeded.tenant_b],
        suspended=[seeded.tenant_a],
        apply=True,
    )

    assert done.returncode == EXIT_REFUSED, f"{done.stdout}\n{done.stderr}"
    assert f"{blocker_rows} (#4390)" in done.stderr
    assert _counts(instance_cfg, seeded) == before
    assert ch.query(instance_cfg, f"SELECT count() FROM {blocker_rows}")[0][0] == 1
