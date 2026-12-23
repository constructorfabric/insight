"""Two tenants with the same M365 source, account and report day stay apart from bronze to gold."""

from __future__ import annotations

from collections.abc import Iterator
from contextlib import AbstractContextManager, contextmanager, nullcontext
from datetime import date, timedelta

import pytest
from conftest import EMAIL, GOLD, gold, key
from dbt.cli.main import dbtRunner
from two_tenants import DBT, OTHER_TENANT, SOURCE, TENANT, TENANTS, Warehouse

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


CALENDAR = "bronze_m365.calendar_events"
CALENDAR_MODELS = ("m365__collab_calendar_activity", "class_collab_calendar_activity")


def _calendar(
    case: Warehouse, tenant: str | None, hours: int, read_until: str = "2026-01-10", email: str = EMAIL
) -> None:
    """A read round of mailbox user-1, completed on `read_until`, with one accepted meeting of `hours` on DAY."""
    read_on = date.fromisoformat(read_until)
    round_id = f"{read_on:%Y%m%d}T020000Z"
    common = {
        "user_id": "user-1",
        "userPrincipalName": email,
        "round_id": round_id,
        "range_start": (read_on - timedelta(days=7)).isoformat(),
        "range_end": (read_on + timedelta(days=30)).isoformat(),
    }
    rows = (
        {
            "unique_key": key(tenant, "user-1", round_id, "event-1"),
            "kind": "event",
            "id": "event-1",
            "type": "singleInstance",
            "start_time": f"{DAY}T09:00:00.0000000",
            "end_time": f"{DAY}T{9 + hours:02d}:00:00.0000000",
            "response": "accepted",
            "showAs": "busy",
            "isCancelled": False,
            "isAllDay": False,
            "other_invitees": 1,
        },
        {"unique_key": key(tenant, "user-1", round_id, "read"), "kind": "read", "read_on": read_until},
    )
    for row in rows:
        case.insert(CALENDAR, tenant, {**common, **row}, extracted=f"{read_until}T02:00:00")


def _calendar_hours(case: Warehouse) -> dict[str, dict[str, object]]:
    silver = case.by_tenant(
        "SELECT insight_tenant_id, email, toInt64(sum(meeting_seconds) / 3600) AS value"
        " FROM silver.class_collab_calendar_activity FINAL"
        f" WHERE insight_source_id = '{SOURCE}' GROUP BY insight_tenant_id, email ORDER BY insight_tenant_id"
    )
    found = gold(case, ("calendar_meeting_hours",))
    return {
        "silver": silver,
        "gold": {
            tenant: [(row["entity_id"], row["value"]) for row in rows if row["value"]] for tenant, rows in found.items()
        },
    }


def _expected_calendar(hours: dict[str, int]) -> dict[str, dict[str, object]]:
    return {
        "silver": {tenant: [{"email": EMAIL, "value": h}] for tenant, h in hours.items()},
        "gold": {tenant: [(EMAIL, float(h))] for tenant, h in hours.items()},
    }


def test_each_tenant_reads_only_its_own_calendar_hours(case: Warehouse) -> None:
    _calendar(case, OTHER_TENANT, hours=1)
    _calendar(case, TENANT, hours=3)
    case.build(GOLD)

    first = _calendar_hours(case)

    _calendar(case, OTHER_TENANT, hours=2, read_until="2026-01-11")
    _calendar(case, TENANT, hours=4, read_until="2026-01-11")
    case.build(GOLD)

    second = _calendar_hours(case)

    assert first == _expected_calendar({OTHER_TENANT: 1, TENANT: 3}), first
    assert second == _expected_calendar({OTHER_TENANT: 2, TENANT: 4}), (
        f"an incremental run must rebuild each tenant from its own newest read: {second}"
    )


@pytest.mark.parametrize("full_refresh", [False, True], ids=["incremental", "full-rebuild"])
def test_a_renamed_sign_in_name_counts_a_meeting_once(case: Warehouse, full_refresh: bool) -> None:
    renamed = "renamed@example.com"
    _calendar(case, TENANT, hours=2)
    case.build(GOLD)
    _calendar(case, TENANT, hours=2, read_until="2026-01-11", email=renamed)
    case.build(GOLD, full_refresh=full_refresh)

    found = gold(case, ("calendar_meeting_hours",))[TENANT]
    counted = {(row["entity_id"], row["day"]): row["value"] for row in found if row["value"]}

    assert counted == {(renamed, DAY): 2.0}, f"the meeting must count once, under the newest name: {found}"


@contextmanager
def _calendar_bronze_absent(case: Warehouse) -> Iterator[None]:
    hidden = f"{CALENDAR}_hidden"
    case.client.command(f"RENAME TABLE {CALENDAR} TO {hidden}")
    try:
        yield
    finally:
        case.client.command(f"RENAME TABLE {hidden} TO {CALENDAR}")


def _calendar_exclusions(case: Warehouse) -> list[str]:
    """Each `model<TAB>reason` line of `list_unbuildable_models` that leaves out or blames a calendar model."""
    printed: list[str] = []
    result = dbtRunner(callbacks=[lambda e: e.info.name == "PrintEvent" and printed.append(e.info.msg)]).invoke(
        [
            "run-operation",
            "list_unbuildable_models",
            "--args",
            "{reasons: true}",
            "--project-dir",
            str(DBT),
            "--profiles-dir",
            str(case.profile),
        ]
    )
    assert result.success, "list_unbuildable_models failed"
    lines = "\n".join(printed).splitlines()
    return [line for line in lines if any(model in line for model in CALENDAR_MODELS)]


@pytest.mark.parametrize("bronze", ["absent", "empty"])
def test_collab_gold_still_builds_while_the_calendar_is_off(case: Warehouse, bronze: str) -> None:
    _report(case, TENANT, count=3)
    calendar_state: AbstractContextManager[None] = (
        _calendar_bronze_absent(case) if bronze == "absent" else nullcontext()
    )

    with calendar_state:
        exclusions = _calendar_exclusions(case)
        case.build(GOLD)
        found = gold(case, MEASURES)

    assert exclusions == [], f"calendar bronze {bronze}: the run would leave out {exclusions}"
    assert {row["measure_key"] for row in found[TENANT]} == set(MEASURES), found[TENANT]
