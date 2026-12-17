"""Two tenants with the same M365 source, account and report day stay apart from bronze to gold."""

from __future__ import annotations

from conftest import EMAIL, GOLD, gold, key
from two_tenants import OTHER_TENANT, SOURCE, TENANT, TENANTS, Warehouse

DAY = "2026-01-05"
# (silver table, column, value per unit of `count`): chat sums two counters, documents two products.
SILVER = (
    ("class_collab_chat_activity", "total_chat_messages", 2),
    ("class_collab_email_activity", "sent_count", 1),
    ("class_collab_meeting_activity", "meetings_attended", 1),
    ("class_collab_document_activity", "viewed_or_edited_count", 2),
)
MEASURES = ("emails_sent", "files_engaged", "meetings_attended", "total_chat_messages")


def _report(
    case: Warehouse, tenant: str | None, count: int, last_activity: str = DAY, extracted: str = "2026-01-10T00:00:00"
) -> None:
    """One day of every M365 report for EMAIL, each activity counter set to `count`."""
    common = {
        "userPrincipalName": EMAIL,
        "reportRefreshDate": DAY,
        "lastActivityDate": last_activity,
        "reportPeriod": "1",
        "isDeleted": False,
        "assignedProducts": '["MICROSOFT 365 E3"]',
    }
    rows = {
        "teams_activity": {
            "teamChatMessageCount": count,
            "privateChatMessageCount": count,
            "postMessages": 0,
            "replyMessages": 0,
            "meetingsAttendedCount": count,
            "meetingsOrganizedCount": 0,
            "audioDuration": f"PT{count}H",
            "isLicensed": True,
        },
        "email_activity": {"sendCount": count, "receiveCount": count, "readCount": count},
        "onedrive_activity": {"viewedOrEditedFileCount": count, "syncedFileCount": 0},
        "sharepoint_activity": {"viewedOrEditedFileCount": count, "syncedFileCount": 0, "visitedPageCount": 0},
    }
    for stream, row in rows.items():
        case.insert(
            f"bronze_m365.{stream}", tenant, {"unique_key": key(tenant, EMAIL, DAY), **common, **row}, extracted
        )


def _silver(case: Warehouse) -> dict[str, dict[str, list[dict[str, object]]]]:
    return {
        table: case.by_tenant(
            f"SELECT insight_tenant_id, email, toInt64(sum({column})) AS value FROM silver.{table} FINAL"
            f" WHERE data_source = 'insight_m365' AND insight_source_id = '{SOURCE}'"
            " GROUP BY insight_tenant_id, email ORDER BY insight_tenant_id"
        )
        for table, column, _ in SILVER
    }


def _expected_silver(counts: dict[str, int]) -> dict[str, dict[str, list[dict[str, object]]]]:
    return {
        table: {tenant: [{"email": EMAIL, "value": count * unit}] for tenant, count in counts.items()}
        for table, _, unit in SILVER
    }


def test_each_tenant_reads_only_its_own_m365_activity(case: Warehouse) -> None:
    _report(case, OTHER_TENANT, count=1)
    _report(case, TENANT, count=3)
    case.build(GOLD)

    silver = _silver(case)
    found = gold(case, MEASURES)

    assert silver == _expected_silver({OTHER_TENANT: 1, TENANT: 3}), silver
    for tenant, count in ((OTHER_TENANT, 1), (TENANT, 3)):
        values = {row["measure_key"]: row["value"] for row in found[tenant]}
        assert set(values) == set(MEASURES), (tenant, found[tenant])
        assert values["emails_sent"] == count, (tenant, values)
        assert values["meetings_attended"] == count, (tenant, values)
        assert values["total_chat_messages"] == 2 * count, (tenant, values)


def test_a_report_copy_in_another_tenant_drops_only_that_tenants_day(case: Warehouse) -> None:
    _report(case, OTHER_TENANT, count=1, last_activity="2026-01-01")
    _report(case, TENANT, count=3)
    case.build(GOLD)

    chat = case.by_tenant(
        "SELECT insight_tenant_id, toInt64(total_chat_messages) AS value FROM silver.class_collab_chat_activity FINAL"
        f" WHERE data_source = 'insight_m365' AND insight_source_id = '{SOURCE}' ORDER BY insight_tenant_id"
    )

    assert chat == {OTHER_TENANT: [], TENANT: [{"value": 6}]}, chat
    assert [row["measure_key"] for row in gold(case, MEASURES)[OTHER_TENANT]] == []


def test_a_tenant_still_reaches_silver_with_a_day_older_than_another_tenants_watermark(case: Warehouse) -> None:
    _report(case, TENANT, count=3, extracted="2026-01-10T00:00:00")
    case.build(GOLD)
    _report(case, OTHER_TENANT, count=1, extracted="2026-01-05T00:00:00")
    case.build(GOLD)

    silver = _silver(case)

    assert {table: sorted(t for t in TENANTS if found[t]) for table, found in silver.items()} == {
        table: sorted(TENANTS) for table, _, _ in SILVER
    }, silver
