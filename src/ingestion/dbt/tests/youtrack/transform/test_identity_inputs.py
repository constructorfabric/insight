import time
from pathlib import Path

import pytest
from conftest import Warehouse, write_profile

# INVARIANT: an arm read as a view expands its whole history chain on each of the three reads of
# union_by_tag, and that plan alone exceeds this cap on empty input.
IDENTITY_INPUTS_MEMORY_BYTES = 150_000_000


def user(email: str) -> dict[str, object]:
    return {
        "unique_key": "synthetic-user",
        "id": "user-1",
        "email": email,
        "fullName": "Example User",
        "login": "example.user",
        "banned": False,
    }


def wait_past_the_last_snapshot_second(case: Warehouse) -> None:
    # INVARIANT: the snapshot stamps `_tracked_at` with second-precision `now()`, and the arm reads only
    # history newer than its last `_synced_at`, so a version captured in the same second is not read.
    deadline = time.monotonic() + 5
    while list(
        case.rows("SELECT now() > (SELECT max(_tracked_at) FROM staging.youtrack__users_snapshot) AS later")
    ) != [{"later": 1}]:
        assert time.monotonic() < deadline, "the ClickHouse clock did not pass the last snapshot second"
        time.sleep(0.1)


def build_identity_inputs(case: Warehouse, capped: Warehouse) -> list[dict[str, object]]:
    case.build()
    capped.build("identity_inputs")
    return list(case.rows("SELECT unique_key, value_type, value FROM staging.youtrack__identity_inputs"))


def test_identity_inputs_build_under_a_memory_cap_and_append_only_new_events(
    case: Warehouse, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setenv("DBT_QUERY_MEMORY_BYTES", str(IDENTITY_INPUTS_MEMORY_BYTES))
    capped = Warehouse(case.client, write_profile(tmp_path))

    case.insert("youtrack_users", user("old@example.com"))
    first = build_identity_inputs(case, capped)
    wait_past_the_last_snapshot_second(case)
    case.insert("youtrack_users", user("new@example.com"), observed="2026-01-11T00:00:00")
    second = build_identity_inputs(case, capped)

    first_keys = {row["unique_key"] for row in first}
    added = [row for row in second if row["unique_key"] not in first_keys]
    assert {"old@example.com"} == {row["value"] for row in first if row["value_type"] == "email"}
    assert len(second) == len({row["unique_key"] for row in second}), "a rebuild appended a duplicate unique_key"
    assert first_keys <= {row["unique_key"] for row in second}
    assert {"new@example.com"} == {row["value"] for row in added if row["value_type"] == "email"}
    assert list(
        case.rows(
            "SELECT count() = uniqExact(unique_key) AS unique FROM identity.identity_inputs FINAL"
            " WHERE insight_source_type = 'youtrack'"
        )
    ) == [{"unique": 1}]
