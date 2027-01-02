"""Two tenants with the same Slack source, member, channel and message ids stay apart from bronze to gold."""

from __future__ import annotations

import pytest
from conftest import EMAIL, GOLD, gold, key
from two_tenants import OTHER_TENANT, SOURCE, TENANT, Warehouse

DAY = "2026-01-05"
MEMBER = "U0000000001"
CHANNEL = "C0000000001"


def _member(case: Warehouse, tenant: str | None, email: str | None = EMAIL, is_bot: bool = False) -> None:
    case.insert(
        "bronze_slack.users",
        tenant,
        {
            "unique_key": key(tenant, MEMBER),
            "user_id": MEMBER,
            "real_name": "Example Member",
            "display_name": "member",
            "deleted": False,
            "email": email,
            "is_restricted": False,
            "is_ultra_restricted": False,
            "is_bot": is_bot,
        },
    )


def _details(case: Warehouse, tenant: str | None, posted: int, extracted: str = "2026-01-10T00:00:00") -> None:
    case.insert(
        "bronze_slack.users_details",
        tenant,
        {
            "unique_key": key(tenant, MEMBER, DAY),
            "date": DAY,
            "team_id": "T0000000001",
            "user_id": MEMBER,
            "email_address": EMAIL,
            "is_guest": False,
            "is_active": True,
            "messages_posted_count": posted,
            "channel_messages_posted_count": posted,
        },
        extracted,
    )


def _messages(case: Warehouse, tenant: str | None, count: int, extracted: str = "2026-01-10T00:00:00") -> None:
    for message in range(count):
        ts = f"1767600000.{message:06d}"
        case.insert(
            "bronze_slack.messages",
            tenant,
            {
                "unique_key": key(tenant, CHANNEL, ts),
                "channel_id": CHANNEL,
                "channel_type": "public_channel",
                "ts": ts,
                "date": DAY,
                "user_id": MEMBER,
            },
            extracted,
        )


def _silver(case: Warehouse) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT insight_tenant_id, email, toInt64(total_chat_messages) AS messages FROM silver.class_collab_chat_activity FINAL"
        f" WHERE data_source = 'insight_slack' AND insight_source_id = '{SOURCE}' ORDER BY insight_tenant_id"
    )


def _gold_messages(case: Warehouse) -> dict[str, list[object]]:
    return {
        tenant: [(row["entity_id"], row["value"]) for row in rows]
        for tenant, rows in gold(case, ("total_chat_messages",)).items()
    }


@pytest.mark.parametrize("write", [_details, _messages], ids=["users_details", "messages"])
def test_each_tenant_reads_only_its_own_slack_messages(case: Warehouse, write) -> None:
    write(case, OTHER_TENANT, 1)
    write(case, TENANT, 3)
    _member(case, OTHER_TENANT)
    _member(case, TENANT)
    case.build(GOLD)

    assert _silver(case) == {OTHER_TENANT: [{"email": EMAIL, "messages": 1}], TENANT: [{"email": EMAIL, "messages": 3}]}
    assert _gold_messages(case) == {OTHER_TENANT: [(EMAIL, 1.0)], TENANT: [(EMAIL, 3.0)]}


@pytest.mark.parametrize("write", [_details, _messages], ids=["users_details", "messages"])
def test_a_bot_flag_in_another_tenant_does_not_drop_this_tenants_member(case: Warehouse, write) -> None:
    write(case, OTHER_TENANT, 1)
    write(case, TENANT, 3)
    _member(case, OTHER_TENANT, is_bot=True)
    _member(case, TENANT)
    case.build(GOLD)

    assert _silver(case) == {OTHER_TENANT: [], TENANT: [{"email": EMAIL, "messages": 3}]}


def test_a_member_email_known_only_in_another_tenant_is_not_borrowed(case: Warehouse) -> None:
    _messages(case, OTHER_TENANT, 1)
    _messages(case, TENANT, 3)
    _member(case, TENANT)
    case.build(GOLD)

    assert _silver(case) == {OTHER_TENANT: [{"email": "", "messages": 1}], TENANT: [{"email": EMAIL, "messages": 3}]}
    assert _gold_messages(case)[TENANT] == [(EMAIL, 3.0)]
    assert EMAIL not in [entity for entity, _ in _gold_messages(case)[OTHER_TENANT]]


def test_analytics_of_another_tenant_do_not_replace_this_tenants_message_count(case: Warehouse) -> None:
    _details(case, OTHER_TENANT, 7)
    _messages(case, TENANT, 3)
    _member(case, OTHER_TENANT)
    _member(case, TENANT)
    case.build(GOLD)

    assert _silver(case) == {OTHER_TENANT: [{"email": EMAIL, "messages": 7}], TENANT: [{"email": EMAIL, "messages": 3}]}


@pytest.mark.parametrize("write", [_details, _messages], ids=["users_details", "messages"])
def test_a_tenant_still_reaches_silver_with_a_day_older_than_another_tenants_watermark(case: Warehouse, write) -> None:
    _member(case, OTHER_TENANT)
    _member(case, TENANT)
    write(case, TENANT, 3, extracted="2026-01-10T00:00:00")
    case.build(GOLD)
    write(case, OTHER_TENANT, 1, extracted="2026-01-05T00:00:00")
    case.build(GOLD)

    assert _silver(case) == {OTHER_TENANT: [{"email": EMAIL, "messages": 1}], TENANT: [{"email": EMAIL, "messages": 3}]}
