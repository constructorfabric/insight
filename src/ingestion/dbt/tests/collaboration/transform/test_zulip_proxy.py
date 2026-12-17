"""Two tenants with the same Zulip source, sender and message ids stay apart from bronze to gold."""

from __future__ import annotations

from conftest import EMAIL, GOLD, gold, key
from two_tenants import OTHER_TENANT, SOURCE, TENANT, Warehouse

SENDER = 101
UNIQ = "message-bucket-1"


def _sender(case: Warehouse, tenant: str | None) -> None:
    case.insert(
        "bronze_zulip_proxy.users",
        tenant,
        {
            "unique_key": key(tenant, str(SENDER)),
            "id": SENDER,
            "email": EMAIL,
            "full_name": "Example Member",
            "role": 400,
            "is_active": True,
        },
    )


def _messages(case: Warehouse, tenant: str | None, count: int, extracted: str = "2026-01-10T00:00:00") -> None:
    case.insert(
        "bronze_zulip_proxy.messages",
        tenant,
        {
            "unique_key": key(tenant, UNIQ),
            "uniq": UNIQ,
            "sender_id": SENDER,
            "count": count,
            "created_at": "2026-01-05T10:00:00Z",
        },
        extracted,
    )


def _silver(case: Warehouse) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT insight_tenant_id, email, toInt64(total_chat_messages) AS messages FROM silver.class_collab_chat_activity FINAL"
        f" WHERE data_source = 'insight_zulip_proxy' AND insight_source_id = '{SOURCE}' ORDER BY insight_tenant_id"
    )


def test_each_tenant_reads_only_its_own_zulip_messages(case: Warehouse) -> None:
    for tenant, count in ((OTHER_TENANT, 1), (TENANT, 3)):
        _sender(case, tenant)
        _messages(case, tenant, count)
    case.build(GOLD)

    found = gold(case, ("total_chat_messages",))

    assert _silver(case) == {OTHER_TENANT: [{"email": EMAIL, "messages": 1}], TENANT: [{"email": EMAIL, "messages": 3}]}
    assert {tenant: [row["value"] for row in rows] for tenant, rows in found.items()} == {
        OTHER_TENANT: [1.0],
        TENANT: [3.0],
    }, found


def test_a_sender_known_only_in_another_tenant_is_not_borrowed(case: Warehouse) -> None:
    _messages(case, OTHER_TENANT, 1)
    _messages(case, TENANT, 3)
    _sender(case, TENANT)
    case.build(GOLD)

    assert _silver(case) == {OTHER_TENANT: [], TENANT: [{"email": EMAIL, "messages": 3}]}


def test_a_tenant_still_reaches_silver_with_a_day_older_than_another_tenants_watermark(case: Warehouse) -> None:
    _sender(case, OTHER_TENANT)
    _sender(case, TENANT)
    _messages(case, TENANT, 3, extracted="2026-01-10T00:00:00")
    case.build(GOLD)
    _messages(case, OTHER_TENANT, 1, extracted="2026-01-05T00:00:00")
    case.build(GOLD)

    assert _silver(case) == {OTHER_TENANT: [{"email": EMAIL, "messages": 1}], TENANT: [{"email": EMAIL, "messages": 3}]}
