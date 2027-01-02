"""What one AI stream looks up in another (seats, sessions, read references, envelopes, event costs) stays in its tenant."""

from __future__ import annotations

import ai_rows
from two_tenants import OTHER_TENANT, TENANT, TENANTS, Warehouse

GOLD = "+ai_metric_observations"


def test_a_seat_type_known_only_in_another_tenant_is_not_borrowed(case: Warehouse) -> None:
    for tenant in TENANTS:
        ai_rows.chatgpt_chat(case, tenant, 2)
    ai_rows.chatgpt_seat(case, TENANT, "seat-of-this-tenant")
    case.build(GOLD)

    seat_types = case.by_tenant(
        "SELECT insight_tenant_id, JSONExtractString(surface_metrics_json, 'seat_type') AS seat_type"
        " FROM silver.class_ai_assistant_usage FINAL WHERE source = 'chatgpt_team' ORDER BY insight_tenant_id"
    )

    assert seat_types == {OTHER_TENANT: [{"seat_type": ""}], TENANT: [{"seat_type": "seat-of-this-tenant"}]}


def test_codex_sessions_known_only_in_another_tenant_are_not_borrowed(case: Warehouse) -> None:
    for tenant in TENANTS:
        ai_rows.chatgpt_codex(case, tenant, 2)
    ai_rows.chatgpt_codex_sessions(case, TENANT, 9)
    case.build(GOLD)

    sessions = case.by_tenant(
        "SELECT insight_tenant_id,"
        " JSONExtractString(tool_action_breakdown_json, 'seen_in_sessions') AS seen,"
        " JSONExtractString(tool_action_breakdown_json, 'sessions_credit_total') AS credits"
        " FROM silver.class_ai_dev_usage FINAL WHERE source = 'chatgpt_team' ORDER BY insight_tenant_id"
    )

    assert sessions == {OTHER_TENANT: [{"seen": "0", "credits": ""}], TENANT: [{"seen": "1", "credits": "9"}]}


def _admitted(case: Warehouse, source: str) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT insight_tenant_id, toInt64(lines_added) AS lines FROM silver.class_ai_dev_usage FINAL"
        f" WHERE source = '{source}' ORDER BY insight_tenant_id"
    )


def test_a_read_reference_of_another_tenant_does_not_judge_this_tenants_codex_read(case: Warehouse) -> None:
    for tenant in TENANTS:
        ai_rows.chatgpt_codex(case, tenant, 2)
    ai_rows.chatgpt_codex_reference(case, OTHER_TENANT, total_users=5)
    case.build(GOLD)

    assert _admitted(case, "chatgpt_team") == {OTHER_TENANT: [], TENANT: [{"lines": 2}]}


def test_a_read_reference_of_another_tenant_does_not_judge_this_tenants_claude_code_read(case: Warehouse) -> None:
    for tenant in TENANTS:
        ai_rows.claude_team_code(case, tenant, 2)
    ai_rows.claude_team_code_reference(case, OTHER_TENANT, total_users=5)
    case.build(GOLD)

    assert _admitted(case, "claude_team") == {OTHER_TENANT: [], TENANT: [{"lines": 2}]}


def test_a_member_envelope_of_another_tenant_does_not_admit_this_tenants_members(case: Warehouse) -> None:
    for tenant in TENANTS:
        ai_rows.claude_team_member(case, tenant, 4)
    ai_rows.claude_team_envelope(case, TENANT)
    case.build(GOLD)

    messages = case.by_tenant(
        "SELECT insight_tenant_id, toInt64(message_count) AS messages FROM silver.class_ai_assistant_usage FINAL"
        " WHERE source = 'claude_team' ORDER BY insight_tenant_id"
    )

    assert messages == {OTHER_TENANT: [], TENANT: [{"messages": 4}]}


def test_cursor_event_costs_stay_with_their_tenant(case: Warehouse) -> None:
    for tenant in TENANTS:
        ai_rows.cursor_daily(case, tenant, 2)
    ai_rows.cursor_usage_event(case, TENANT, 150)
    case.build(GOLD)

    costs = case.by_tenant(
        "SELECT insight_tenant_id, cost_cents FROM silver.class_ai_dev_usage FINAL"
        " WHERE source = 'cursor' ORDER BY insight_tenant_id"
    )

    assert costs == {OTHER_TENANT: [{"cost_cents": None}], TENANT: [{"cost_cents": 150}]}


def test_identity_inputs_of_a_shared_account_keep_each_tenants_name(case: Warehouse) -> None:
    for tenant, name in ((OTHER_TENANT, "Other Name"), (TENANT, "This Name")):
        ai_rows.chatgpt_seat(case, tenant, "plus", name=name)
        ai_rows.claude_team_member_roster(case, tenant, name)
        ai_rows.cursor_member(case, tenant, name)
    case.build("+chatgpt_team__identity_inputs +claude_team__identity_inputs +seed_identity_inputs_from_cursor")

    names = case.by_tenant(
        "SELECT toString(insight_tenant_id) AS insight_tenant_id, insight_source_type AS source, value FROM ("
        + " UNION ALL ".join(
            f"SELECT insight_tenant_id, insight_source_type, value_type, value FROM staging.{model}"
            for model in (
                "chatgpt_team__identity_inputs",
                "claude_team__identity_inputs",
                "seed_identity_inputs_from_cursor",
            )
        )
        + ") WHERE value_type = 'display_name' ORDER BY insight_tenant_id, source"
    )

    assert names == {
        OTHER_TENANT: [
            {"source": source, "value": "Other Name"} for source in ("chatgpt-team", "claude-team", "cursor")
        ],
        TENANT: [{"source": source, "value": "This Name"} for source in ("chatgpt-team", "claude-team", "cursor")],
    }
