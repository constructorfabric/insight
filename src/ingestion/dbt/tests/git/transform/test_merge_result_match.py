from __future__ import annotations

import pytest
from dbt.cli.main import dbtRunner
from two_tenants import DBT, Warehouse

REPOSITORY = (
    "'tenant' AS insight_tenant_id, 'source' AS insight_source_id, 'acme' AS project_key,"
    " 'platform' AS repo_slug, 'insight_github' AS data_source"
)
TWIN_A = "abcdef012345".ljust(40, "a")
TWIN_B = "abcdef012345".ljust(40, "b")
NEIGHBOUR = "abcdef099999".ljust(40, "c")
COLLECTED = [TWIN_A, TWIN_B, NEIGHBOUR]

MERGED_REQUESTS = 1_000
LINKED_PER_REQUEST = 100
MEMORY_LIMIT_BYTES = 100_000_000


@pytest.fixture(scope="module")
def condition(warehouse: Warehouse) -> str:
    inline = "{{ git_merge_result_match('prs', 'result') }}"
    result = dbtRunner().invoke(
        ["compile", "--project-dir", str(DBT), "--profiles-dir", str(warehouse.profile), "--quiet", "--inline", inline]
    )
    assert result.success, result.exception
    return result.result.results[0].node.compiled_code


@pytest.mark.parametrize(
    ("reported", "matched"),
    [
        pytest.param(NEIGHBOUR, [NEIGHBOUR], id="full hash"),
        pytest.param(NEIGHBOUR[:12], [NEIGHBOUR], id="12-character prefix"),
        pytest.param(TWIN_A[:12], [TWIN_A, TWIN_B], id="prefix of two commits"),
        pytest.param(TWIN_A[:7], COLLECTED, id="shortest prefix"),
    ],
)
def test_a_reported_hash_matches_every_commit_it_is_a_prefix_of(
    warehouse: Warehouse, condition: str, reported: str, matched: list[str]
) -> None:
    rows = warehouse.client.query(
        f"SELECT result.commit_hash FROM (SELECT {REPOSITORY}, {{reported:String}} AS merge_commit_hash) AS prs"
        f" INNER JOIN (SELECT {REPOSITORY}, arrayJoin({{collected:Array(String)}}) AS commit_hash) AS result"
        f" ON {condition} ORDER BY result.commit_hash",
        parameters={"reported": reported, "collected": COLLECTED},
    ).result_rows

    assert [commit for (commit,) in rows] == matched, f"should match {reported!r} to {matched}: {rows}"


def test_a_request_is_not_paired_with_every_commit_of_its_repository(warehouse: Warehouse, condition: str) -> None:
    # INVARIANT: each pair copies the linked hashes, so a join that makes extra pairs exceeds the memory limit.
    rows = warehouse.client.query(
        "SELECT count(), sum(length(prs.linked_hashes[1])) FROM ("
        f"SELECT {REPOSITORY}, lower(hex(SHA1(toString(number)))) AS commit_hash"
        f" FROM numbers({MERGED_REQUESTS})) AS result"
        f" INNER JOIN (SELECT {REPOSITORY}, lower(hex(SHA1(toString(number)))) AS merge_commit_hash,"
        f" arrayMap(i -> lower(hex(SHA1(concat(toString(number), '-', toString(i))))), range({LINKED_PER_REQUEST}))"
        f" AS linked_hashes FROM numbers({MERGED_REQUESTS})) AS prs ON {condition}",
        settings={"max_memory_usage": MEMORY_LIMIT_BYTES},
    ).result_rows

    assert rows == [(MERGED_REQUESTS, MERGED_REQUESTS * 40)], (
        f"should match {MERGED_REQUESTS} requests within {MEMORY_LIMIT_BYTES} bytes: {rows}"
    )
