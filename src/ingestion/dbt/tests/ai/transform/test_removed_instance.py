"""A removed AI connector instance comes back whole, also when another connector uses its source id."""

from __future__ import annotations

from collections.abc import Callable

import ai_rows
import pytest
from two_tenants import OTHER_TENANT, TENANT, Warehouse

EARLIER_DAYS = {"2026-03-08": 3, "2026-03-09": 4}


@pytest.mark.parametrize(
    ("silver", "removed", "running"),
    [
        ("class_ai_dev_usage", ai_rows.claude_team_code, ai_rows.cursor_daily),
        ("class_ai_assistant_usage", ai_rows.claude_team_member_with_envelope, ai_rows.chatgpt_chat),
    ],
    ids=["dev-usage", "assistant-usage"],
)
def test_the_newer_rows_of_another_connector_with_the_same_source_id_hide_no_row_that_comes_back(
    case: Warehouse, silver: str, removed: Callable[..., None], running: Callable[..., None]
) -> None:
    for tenant in (OTHER_TENANT, TENANT):
        for day, value in EARLIER_DAYS.items():
            removed(case, tenant, value, day=day, extracted=f"{day}T12:00:00")
        running(case, tenant, 9, day="2026-03-19", extracted="2026-03-20T00:00:00")
    case.build(f"+{silver}")
    before = _rows_by_source(case, silver)
    assert before[TENANT]["claude_team"] == len(EARLIER_DAYS)

    case.set_removed("claude-team", True, version=1)
    case.build(silver, full_refresh=True)
    assert "claude_team" not in _rows_by_source(case, silver)[TENANT]

    case.set_removed("claude-team", False, version=2)
    case.build(silver)

    assert _rows_by_source(case, silver) == before


def _rows_by_source(case: Warehouse, silver: str) -> dict[str, dict[str, int]]:
    counted = case.by_tenant(
        f"SELECT insight_tenant_id, source, count() AS rows FROM silver.{silver} FINAL GROUP BY insight_tenant_id, source"
    )
    return {tenant: {str(row["source"]): int(str(row["rows"])) for row in rows} for tenant, rows in counted.items()}
