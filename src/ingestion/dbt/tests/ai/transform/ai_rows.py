"""Bronze rows of the AI connectors, one writer per stream, keyed the way each connector keys them."""

from __future__ import annotations

from datetime import UTC, datetime

from two_tenants import SOURCE, Warehouse

EMAIL = "person@example.com"
USER = "user-1"
DAY = "2026-03-10"
EXTRACTED = "2026-03-20T00:00:00"


def key(tenant: str | None, *parts: object) -> str:
    return "-".join((str(tenant), SOURCE, *(str(part) for part in parts)))


def epoch_ms(day: str) -> int:
    return int(datetime.fromisoformat(day).replace(tzinfo=UTC).timestamp() * 1000)


def chatgpt_chat(case: Warehouse, tenant: str | None, value: int, day: str = DAY, extracted: str = EXTRACTED) -> None:
    case.insert(
        "bronze_chatgpt_team.chatgpt_team_chat_activity",
        tenant,
        {"unique_key": key(tenant, EMAIL, day), "date": day, "email": EMAIL, "seat_type": "", "messages": value},
        extracted,
    )


def chatgpt_seat(case: Warehouse, tenant: str, seat_type: str, name: str = "Example Person") -> None:
    case.insert(
        "bronze_chatgpt_team.chatgpt_team_seats",
        tenant,
        {"unique_key": key(tenant, USER), "user_id": USER, "email": EMAIL, "name": name, "seat_type": seat_type},
    )


def chatgpt_codex(case: Warehouse, tenant: str | None, value: int, day: str = DAY, extracted: str = EXTRACTED) -> None:
    case.insert(
        "bronze_chatgpt_team.chatgpt_team_codex_user_daily",
        tenant,
        {
            "unique_key": key(tenant, USER, day),
            "date": day,
            "email": EMAIL,
            "user_id": USER,
            "n_threads": value,
            "lines_added": value,
            "credits": value,
        },
        extracted,
    )


def chatgpt_codex_sessions(case: Warehouse, tenant: str, credits: int, day: str = DAY) -> None:
    case.insert(
        "bronze_chatgpt_team.chatgpt_team_codex_sessions_daily",
        tenant,
        {"unique_key": key(tenant, USER, day), "date": day, "user_id": USER, "credit_total": credits},
        EXTRACTED,
    )


def chatgpt_codex_reference(case: Warehouse, tenant: str, total_users: int, day: str = DAY) -> None:
    case.insert(
        "bronze_chatgpt_team.chatgpt_team_codex_user_daily_org",
        tenant,
        {"unique_key": key(tenant, day), "date": day, "total_users": total_users},
        EXTRACTED,
    )


def claude_enterprise(
    case: Warehouse, tenant: str | None, value: int, day: str = DAY, extracted: str = EXTRACTED
) -> None:
    case.insert(
        "bronze_claude_enterprise.claude_enterprise_users",
        tenant,
        {
            "unique_key": key(tenant, USER, day),
            "date": day,
            "user_id": USER,
            "user_email": EMAIL,
            "code_lines_added": value,
            "code_session_count": 1,
            "chat_conversation_count": 1,
            "chat_message_count": value,
        },
        extracted,
    )


def claude_team_code(
    case: Warehouse, tenant: str | None, value: int, day: str = DAY, extracted: str = EXTRACTED
) -> None:
    case.insert(
        "bronze_claude_team.claude_team_code_metrics",
        tenant,
        {
            "unique_key": key(tenant, EMAIL, day),
            "metric_date": day,
            "email": EMAIL,
            "status": "active",
            "total_sessions": 1,
            "total_lines_accepted": value,
        },
        extracted,
    )


def claude_team_code_reference(case: Warehouse, tenant: str, total_users: int, day: str = DAY) -> None:
    case.insert(
        "bronze_claude_team.claude_team_code_metrics_org",
        tenant,
        {"unique_key": key(tenant, day), "metric_date": day, "total_users": total_users},
        EXTRACTED,
    )


def claude_team_member(
    case: Warehouse, tenant: str | None, value: int, day: str = DAY, extracted: str = EXTRACTED
) -> None:
    case.insert(
        "bronze_claude_team.claude_team_member_activity",
        tenant,
        {
            "unique_key": key(tenant, USER, day),
            "metric_date": day,
            "account_uuid": USER,
            "email": EMAIL,
            "chat_count": 1,
            "message_count": value,
        },
        extracted,
    )


def claude_team_envelope(
    case: Warehouse, tenant: str | None, members: int = 1, day: str = DAY, extracted: str = EXTRACTED
) -> None:
    case.insert(
        "bronze_claude_team.claude_team_member_activity_org",
        tenant,
        {
            "unique_key": key(tenant, day, 1),
            "metric_date": day,
            "page": 1,
            "total": members,
            "members_returned": members,
            "has_more": False,
            "truncated": False,
        },
        extracted,
    )


def claude_team_member_with_envelope(
    case: Warehouse, tenant: str | None, value: int, day: str = DAY, extracted: str = EXTRACTED
) -> None:
    claude_team_envelope(case, tenant, 1, day, extracted)
    claude_team_member(case, tenant, value, day, extracted)


def claude_team_member_roster(case: Warehouse, tenant: str, name: str) -> None:
    case.insert(
        "bronze_claude_team.claude_team_members",
        tenant,
        {
            "unique_key": key(tenant, USER),
            "account": f'{{"uuid": "{USER}", "email_address": "{EMAIL}", "full_name": "{name}"}}',
            "role": "user",
            "seat_tier": "team_standard",
        },
    )


def claude_team_overage(
    case: Warehouse, tenant: str | None, used_cents: int, extracted: str = EXTRACTED, tier: str = "team_standard"
) -> None:
    case.insert(
        "bronze_claude_team.claude_team_overage_spend",
        tenant,
        {
            "unique_key": key(tenant, USER, extracted[:10]),
            "snapshot_date": extracted[:10],
            "account_uuid": USER,
            "account_email": EMAIL,
            "seat_tier": tier,
            "is_enabled": True,
            "monthly_credit_limit": 10000,
            "used_credits": used_cents,
            "currency": "USD",
        },
        extracted,
    )


def claude_team_invoice(
    case: Warehouse, tenant: str | None, seat_cents: int, period_start: str = "2026-03-01", extracted: str = EXTRACTED
) -> None:
    case.insert(
        "bronze_claude_team_invoices.claude_team_invoice_lines",
        tenant,
        {
            "unique_key": key(tenant, "in_1", "il_1"),
            "chain_status": "ok",
            "invoice_id": "in_1",
            "invoice_status": "paid",
            "invoice_currency": "usd",
            "invoice_total_excluding_tax": seat_cents,
            "line_id": "il_1",
            "product_id": "prod_team_standard",
            "category": "subscriptions",
            "is_proration": False,
            "amount": seat_cents,
            "currency": "usd",
            "quantity": 1,
            "seat_unit_amount": seat_cents,
            "period_start_ts": epoch_ms(period_start) // 1000,
        },
        extracted,
    )


def cursor_daily(case: Warehouse, tenant: str | None, value: int, day: str = DAY, extracted: str = EXTRACTED) -> None:
    case.insert(
        "bronze_cursor.cursor_daily_usage",
        tenant,
        {
            "unique_key": key(tenant, USER, epoch_ms(day)),
            "userId": USER,
            "email": EMAIL,
            "date": epoch_ms(day),
            "isActive": True,
            "acceptedLinesAdded": value,
            "totalLinesAdded": value,
        },
        extracted,
    )


def cursor_usage_event(case: Warehouse, tenant: str, charged_cents: int, day: str = DAY) -> None:
    timestamp = str(epoch_ms(day) + 3_600_000)
    case.insert(
        "bronze_cursor.cursor_usage_events",
        tenant,
        {
            "unique_key": key(tenant, EMAIL, timestamp),
            "userEmail": EMAIL,
            "timestamp": timestamp,
            "chargedCents": charged_cents,
        },
    )


def cursor_member(case: Warehouse, tenant: str, name: str) -> None:
    case.insert(
        "bronze_cursor.cursor_members",
        tenant,
        {
            "unique_key": key(tenant, USER),
            "id": USER,
            "name": name,
            "email": EMAIL,
            "role": "member",
            "isRemoved": False,
        },
    )
