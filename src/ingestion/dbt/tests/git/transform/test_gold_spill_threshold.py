"""The spill limit of the gold aggregations leaves room for the join of the same query."""

from __future__ import annotations

import json

import pytest
from dbt.cli.main import dbtRunner
from two_tenants import DBT, Warehouse

ROWS = 6_000_000
JOINED_ROWS = 560_000
GIB = 2**30


def _settings(warehouse: Warehouse, overrides: dict[str, int]) -> dict[str, object]:
    inline = f"{{{{ metric_serving_query_settings(query_settings_overrides={overrides}) | tojson }}}}"
    result = dbtRunner().invoke(
        ["compile", "--project-dir", str(DBT), "--profiles-dir", str(warehouse.profile), "--quiet", "--inline", inline]
    )
    assert result.success, result.exception
    return json.loads(result.result.results[0].node.compiled_code)


def test_an_aggregation_over_a_large_join_does_not_spill_each_block(warehouse: Warehouse) -> None:
    settings = _settings(warehouse, {})
    blocks = ROWS // int(str(settings["max_block_size"]))

    # INVARIANT: the joined side fills most of max_bytes_in_join, so the hash table alone reaches a limit of that size.
    query = warehouse.client.query(
        "SELECT count(), sum(padding) FROM (SELECT facts.grp, any(length(joined.pad)) AS padding"
        f" FROM (SELECT number % {JOINED_ROWS} AS id, intHash64(number) % {ROWS // 2} AS grp FROM numbers({ROWS})) AS facts"
        f" INNER JOIN (SELECT number AS id, repeat('x', 420) AS pad FROM numbers({JOINED_ROWS})) AS joined"
        " ON joined.id = facts.id GROUP BY facts.grp)",
        settings=settings,
    )
    warehouse.client.command("SYSTEM FLUSH LOGS")
    ((spilled_parts, peak_bytes),) = warehouse.client.query(
        "SELECT ProfileEvents['ExternalAggregationWritePart'], memory_usage FROM system.query_log"
        " WHERE type = 'QueryFinish' AND query_id = {query_id:String}",
        parameters={"query_id": query.query_id},
    ).result_rows

    assert spilled_parts < blocks // 10, f"should spill few of {blocks} blocks: {spilled_parts}, peak {peak_bytes}"


@pytest.mark.parametrize(
    ("overrides", "spill_bytes"),
    [
        pytest.param({}, GIB // 2, id="default limit"),
        pytest.param({"max_memory_usage": 4 * GIB}, GIB, id="raised limit"),
        pytest.param(
            {"max_memory_usage": 4 * GIB, "max_bytes_before_external_group_by": GIB // 4},
            GIB // 4,
            id="own spill limit",
        ),
    ],
)
def test_the_spill_limit_follows_the_memory_limit_of_the_model(
    warehouse: Warehouse, overrides: dict[str, int], spill_bytes: int
) -> None:
    assert _settings(warehouse, overrides)["max_bytes_before_external_group_by"] == spill_bytes
