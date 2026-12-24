"""The staging-reaches-silver check runs within a memory budget on a cold server.

The check compiles to one anti-join per (class, producer) pair the closure built.
Without hash-table size statistics from an earlier run, `parallel_hash` takes a
table per thread for each join, so the default join algorithm costs GiBs over
empty tables and the check fails at a small ClickHouse memory limit.
"""

from __future__ import annotations

from insight_datapath import clickhouse as ch
from insight_datapath.dbt_runner import DbtRunner
from insight_datapath.instance import InstanceConfig

CHECK = "test.ingestion.assert_staging_rows_reach_silver"

COLD = {"collect_hash_table_stats_during_joins": 0, "max_threads": 8}
BUDGET_BYTES = 100_000_000


def test_the_staging_reaches_silver_check_fits_a_memory_budget_on_a_cold_server(
    instance_cfg: InstanceConfig, dbt_runner: DbtRunner
) -> None:
    check = dbt_runner.compile("assert_staging_rows_reach_silver")[CHECK]
    settings = check["config"]["query_settings"]
    assert settings["join_algorithm"] == "hash", f"query_settings: {settings}"

    sql = check["compiled_code"]
    joins = sql.count("LEFT ANTI JOIN")
    assert joins > 1, f"the closure gave the check {joins} anti-join(s); the budget proves nothing"

    budget = settings | COLD | {"max_memory_usage": BUDGET_BYTES}
    with ch.client(instance_cfg) as client:
        client.query(sql, settings=budget)
