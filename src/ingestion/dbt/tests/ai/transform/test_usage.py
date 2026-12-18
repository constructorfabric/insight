"""AI usage of two tenants with the same source, user and email ids stays apart from bronze to gold."""

from __future__ import annotations

from collections.abc import Callable
from typing import NamedTuple

import ai_rows
import pytest
from two_tenants import OTHER_TENANT, TENANT, Warehouse

GOLD = "+ai_metric_observations"


class Stream(NamedTuple):
    write: Callable[..., None]
    silver: str
    source: str
    column: str
    measure: str


STREAMS = {
    "chatgpt-team-chat": Stream(
        ai_rows.chatgpt_chat, "class_ai_assistant_usage", "chatgpt_team", "message_count", "assistant_messages"
    ),
    "chatgpt-team-codex": Stream(
        ai_rows.chatgpt_codex, "class_ai_dev_usage", "chatgpt_team", "lines_added", "accepted_lines"
    ),
    "claude-enterprise-code": Stream(
        ai_rows.claude_enterprise, "class_ai_dev_usage", "claude_enterprise", "lines_added", "accepted_lines"
    ),
    "claude-enterprise-chat": Stream(
        ai_rows.claude_enterprise,
        "class_ai_assistant_usage",
        "claude_enterprise",
        "message_count",
        "assistant_messages",
    ),
    "claude-team-code": Stream(
        ai_rows.claude_team_code, "class_ai_dev_usage", "claude_team", "lines_added", "accepted_lines"
    ),
    "claude-team-chat": Stream(
        ai_rows.claude_team_member_with_envelope,
        "class_ai_assistant_usage",
        "claude_team",
        "message_count",
        "assistant_messages",
    ),
    "cursor": Stream(ai_rows.cursor_daily, "class_ai_dev_usage", "cursor", "lines_added", "accepted_lines"),
}
streams = pytest.mark.parametrize("stream", list(STREAMS.values()), ids=list(STREAMS))


def silver_values(case: Warehouse, stream: Stream) -> list[dict[str, object]]:
    return case.rows(
        f"SELECT insight_tenant_id, email, toString(day) AS day, toInt64({stream.column}) AS value"
        f" FROM silver.{stream.silver} FINAL WHERE source = '{stream.source}' ORDER BY insight_tenant_id, day"
    )


def gold_values(case: Warehouse, measure: str) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT insight_tenant_id, entity_id, toInt64(sum(value)) AS value FROM insight.ai_metric_observations"
        f" WHERE measure_key = '{measure}' GROUP BY insight_tenant_id, entity_id ORDER BY insight_tenant_id"
    )


@streams
def test_each_tenant_reads_only_its_own_ai_usage(case: Warehouse, stream: Stream) -> None:
    stream.write(case, OTHER_TENANT, 3)
    stream.write(case, TENANT, 7)
    case.build(GOLD)

    assert silver_values(case, stream) == [
        {"insight_tenant_id": OTHER_TENANT, "email": ai_rows.EMAIL, "day": ai_rows.DAY, "value": 3},
        {"insight_tenant_id": TENANT, "email": ai_rows.EMAIL, "day": ai_rows.DAY, "value": 7},
    ]
    assert gold_values(case, stream.measure) == {
        OTHER_TENANT: [{"entity_id": ai_rows.EMAIL, "value": 3}],
        TENANT: [{"entity_id": ai_rows.EMAIL, "value": 7}],
    }


@streams
def test_a_tenant_still_reaches_silver_with_rows_older_than_another_tenants_watermark(
    case: Warehouse, stream: Stream
) -> None:
    stream.write(case, TENANT, 7, day="2026-03-10", extracted="2026-03-20T00:00:00")
    case.build(GOLD)
    stream.write(case, OTHER_TENANT, 3, day="2026-01-05", extracted="2026-01-06T00:00:00")
    case.build(GOLD)

    assert silver_values(case, stream) == [
        {"insight_tenant_id": OTHER_TENANT, "email": ai_rows.EMAIL, "day": "2026-01-05", "value": 3},
        {"insight_tenant_id": TENANT, "email": ai_rows.EMAIL, "day": "2026-03-10", "value": 7},
    ]


@pytest.mark.parametrize("tenant", [None, "", "not-a-uuid"], ids=["null", "empty", "not-uuid"])
@streams
def test_a_bronze_row_without_a_valid_tenant_fails_the_build(
    case: Warehouse, stream: Stream, tenant: str | None
) -> None:
    stream.write(case, TENANT, 7)
    stream.write(case, tenant, 3)

    built, log = case.build_status(GOLD)

    assert not built, f"{stream.source}: a bronze row with tenant {tenant!r} reached silver"
    assert "not a UUID" in log, log
