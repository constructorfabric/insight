"""Two tenants with the same Zoom source, meeting, participant and user ids stay apart from bronze to gold."""

from __future__ import annotations

from datetime import UTC, datetime, timedelta

from conftest import EMAIL, GOLD, gold, key
from two_tenants import OTHER_TENANT, SOURCE, TENANT, TENANTS, Warehouse

# INVARIANT: zoom__meeting_sessions re-reads only meetings extracted within its lookback from now().
NOW = datetime.now(UTC).replace(microsecond=0, tzinfo=None)
MEETING_DAY = (NOW - timedelta(days=3)).date()
DAY = MEETING_DAY.isoformat()
EXTRACTED = (NOW - timedelta(days=1)).isoformat()
EARLIER = (NOW - timedelta(days=2)).isoformat()
# INVARIANT: the incremental watermark lags the newest extract by 3 days; OLD_EXTRACTED is outside it.
OLD_DAY = (NOW - timedelta(days=21)).date().isoformat()
OLD_EXTRACTED = (NOW - timedelta(days=20)).isoformat()
LATEST_DAY = (NOW - timedelta(days=11)).date().isoformat()
LATEST_EXTRACTED = (NOW - timedelta(days=10)).isoformat()
ACTIVITY = "zoom__meeting_sessions zoom__collab_meeting_activity"
JOINED = MEETING_DAY.strftime("%m/%d/%Y")
PEER = "peer@example.com"
GUEST = "Example Guest"
GUEST_EMAIL = "guest@example.com"
MEETING_ID = 100


def _meeting(
    case: Warehouse,
    tenant: str | None,
    uuid: str,
    start: str,
    end: str,
    host: str = EMAIL,
    extracted: str = EXTRACTED,
    day: str = DAY,
) -> None:
    case.insert(
        "bronze_zoom.meetings",
        tenant,
        {
            "unique_key": key(tenant, uuid),
            "uuid": uuid,
            "id": MEETING_ID,
            "topic": "Example meeting",
            "host": "Example Host",
            "email": host,
            "start_time": f"{day}T{start}:00Z",
            "end_time": f"{day}T{end}:00Z",
        },
        extracted,
    )


def _participant(
    case: Warehouse,
    tenant: str | None,
    uuid: str,
    participant: str,
    email: str,
    start: str,
    end: str,
    name: str = "Example Member",
    extracted: str = EXTRACTED,
    day: str = DAY,
) -> None:
    join_time = f"{day}T{start}:00Z"
    case.insert(
        "bronze_zoom.participants",
        tenant,
        {
            "unique_key": key(tenant, uuid, participant, join_time),
            "id": participant,
            "participant_uuid": participant,
            "user_name": name,
            "email": email,
            "join_time": join_time,
            "leave_time": f"{day}T{end}:00Z",
            "status": "in_meeting",
            "meeting_uuid": uuid,
        },
        extracted,
    )


def _user(case: Warehouse, tenant: str, name: str, email: str) -> None:
    case.insert(
        "bronze_zoom.users",
        tenant,
        {"unique_key": key(tenant, "user-1"), "id": "user-1", "display_name": name, "email": email},
        EXTRACTED,
    )


def _pair(
    case: Warehouse, tenant: str | None, uuid: str, start: str, end: str, extracted: str = EXTRACTED, day: str = DAY
) -> None:
    """A meeting EMAIL hosts and attends with PEER for its whole length."""
    _meeting(case, tenant, uuid, start, end, extracted=extracted, day=day)
    _participant(case, tenant, uuid, "participant-member", EMAIL, start, end, extracted=extracted, day=day)
    _participant(
        case, tenant, uuid, "participant-peer", PEER, start, end, name="Example Peer", extracted=extracted, day=day
    )


def _silver(case: Warehouse, person: str = EMAIL) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT insight_tenant_id, person_key, meetings_attended, toInt64(ifNull(meetings_organized, 0)) AS organized,"
        " toInt64(ifNull(audio_duration_seconds, 0)) AS seconds"
        " FROM silver.class_collab_meeting_activity FINAL"
        f" WHERE data_source = 'insight_zoom' AND insight_source_id = '{SOURCE}' AND person_key = '{person}'"
        " ORDER BY insight_tenant_id"
    )


def test_each_tenant_reads_only_its_own_zoom_meetings(case: Warehouse) -> None:
    _pair(case, OTHER_TENANT, "meeting-uuid-1", "10:00", "11:00")
    _pair(case, TENANT, "meeting-uuid-1", "10:00", "12:00")
    case.build(GOLD)

    found = gold(case, ("meeting_hours", "meetings_attended", "meetings_organized"))

    assert _silver(case) == {
        OTHER_TENANT: [{"person_key": EMAIL, "meetings_attended": 1, "organized": 1, "seconds": 3600}],
        TENANT: [{"person_key": EMAIL, "meetings_attended": 1, "organized": 1, "seconds": 7200}],
    }
    hours = {
        tenant: [r["value"] for r in rows if r["entity_id"] == EMAIL and r["measure_key"] == "meeting_hours"]
        for tenant, rows in found.items()
    }
    assert hours == {OTHER_TENANT: [1.0], TENANT: [2.0]}, found


def test_company_in_another_tenants_meeting_is_not_borrowed(case: Warehouse) -> None:
    _meeting(case, OTHER_TENANT, "meeting-uuid-1", "10:00", "11:00")
    _participant(case, OTHER_TENANT, "meeting-uuid-1", "participant-member", EMAIL, "10:00", "11:00")
    _pair(case, TENANT, "meeting-uuid-1", "10:00", "11:00")
    case.build(GOLD)

    assert _silver(case) == {
        OTHER_TENANT: [{"person_key": EMAIL, "meetings_attended": 0, "organized": 0, "seconds": 0}],
        TENANT: [{"person_key": EMAIL, "meetings_attended": 1, "organized": 1, "seconds": 3600}],
    }


def test_a_display_name_known_only_in_another_tenant_is_not_resolved_here(case: Warehouse) -> None:
    for tenant in (OTHER_TENANT, TENANT):
        _pair(case, tenant, "meeting-uuid-1", "10:00", "11:00")
        _participant(case, tenant, "meeting-uuid-1", "participant-guest", "", "10:00", "11:00", name=GUEST)
    _user(case, TENANT, GUEST, GUEST_EMAIL)
    case.build(GOLD)

    guest_keys = case.by_tenant(
        "SELECT insight_tenant_id, person_key FROM silver.class_collab_meeting_activity FINAL"
        f" WHERE data_source = 'insight_zoom' AND person_key NOT IN ('{EMAIL}', '{PEER}') ORDER BY insight_tenant_id"
    )

    assert guest_keys == {
        OTHER_TENANT: [{"person_key": f"zoom-guest:{GUEST.lower()}"}],
        TENANT: [{"person_key": GUEST_EMAIL}],
    }, guest_keys


def test_sessions_of_another_tenant_do_not_stitch_this_tenants_meetings(case: Warehouse) -> None:
    _pair(case, TENANT, "meeting-uuid-1", "10:00", "10:30")
    _pair(case, TENANT, "meeting-uuid-2", "11:30", "12:00")
    _pair(case, OTHER_TENANT, "meeting-uuid-3", "10:31", "11:29")
    case.build(GOLD)

    assert _silver(case) == {
        OTHER_TENANT: [{"person_key": EMAIL, "meetings_attended": 1, "organized": 1, "seconds": 3480}],
        TENANT: [{"person_key": EMAIL, "meetings_attended": 2, "organized": 2, "seconds": 3600}],
    }


def test_an_internal_meeting_of_another_tenant_stays_external_here(case: Warehouse) -> None:
    _pair(case, OTHER_TENANT, "meeting-uuid-1", "10:00", "11:00")
    case.insert(
        "bronze_zoom.joined_meetings",
        TENANT,
        {
            "unique_key": key(TENANT, "meeting-uuid-1", "user-1", f"{JOINED} 10:00"),
            "uuid": "meeting-uuid-1",
            "id": MEETING_ID,
            "user_id": "user-1",
            "user_email": EMAIL,
            "join_time": f"{JOINED} 10:00",
            "leave_time": f"{JOINED} 10:45",
        },
        EXTRACTED,
    )
    case.build(GOLD)

    assert _silver(case) == {
        OTHER_TENANT: [{"person_key": EMAIL, "meetings_attended": 1, "organized": 1, "seconds": 3600}],
        TENANT: [{"person_key": EMAIL, "meetings_attended": 1, "organized": 0, "seconds": 2700}],
    }


def test_a_tenant_still_reaches_silver_with_a_meeting_older_than_another_tenants_watermark(case: Warehouse) -> None:
    _pair(case, TENANT, "meeting-uuid-1", "10:00", "12:00", extracted=EXTRACTED)
    case.build(GOLD)
    _pair(case, OTHER_TENANT, "meeting-uuid-1", "10:00", "11:00", extracted=EARLIER)
    case.build(GOLD)

    sessions = case.by_tenant(
        "SELECT insight_tenant_id, uuid FROM staging.zoom__meeting_sessions FINAL ORDER BY insight_tenant_id"
    )

    assert sessions == {OTHER_TENANT: [{"uuid": "meeting-uuid-1"}], TENANT: [{"uuid": "meeting-uuid-1"}]}, sessions
    assert _silver(case) == {
        OTHER_TENANT: [{"person_key": EMAIL, "meetings_attended": 1, "organized": 1, "seconds": 3600}],
        TENANT: [{"person_key": EMAIL, "meetings_attended": 1, "organized": 1, "seconds": 7200}],
    }


def _activity(case: Warehouse) -> list[dict[str, object]]:
    columns = [
        name
        for (name,) in case.client.query(
            "SELECT name FROM system.columns WHERE database = 'staging' AND table = 'zoom__collab_meeting_activity'"
            " AND name != '_version' ORDER BY position"
        ).result_rows
    ]
    return case.rows(
        f"SELECT {', '.join(columns)} FROM staging.zoom__collab_meeting_activity FINAL ORDER BY unique_key"
    )


def test_an_incremental_run_builds_what_a_full_rebuild_builds(case: Warehouse) -> None:
    for tenant in TENANTS:
        _pair(case, tenant, "meeting-uuid-1", "10:00", "11:00", extracted=OLD_EXTRACTED, day=OLD_DAY)
        _pair(case, tenant, "meeting-uuid-2", "10:00", "11:00", extracted=OLD_EXTRACTED)
        _pair(case, tenant, "meeting-uuid-5", "10:00", "11:00", extracted=LATEST_EXTRACTED, day=LATEST_DAY)
    case.build(ACTIVITY)
    _participant(
        case,
        OTHER_TENANT,
        "meeting-uuid-1",
        "participant-guest",
        GUEST_EMAIL,
        "10:30",
        "11:00",
        name=GUEST,
        day=OLD_DAY,
    )
    _pair(case, TENANT, "meeting-uuid-3", "12:00", "12:30")
    case.insert(
        "bronze_zoom.joined_meetings",
        TENANT,
        {
            "unique_key": key(TENANT, "meeting-uuid-4", "user-1", f"{JOINED} 14:00"),
            "uuid": "meeting-uuid-4",
            "id": MEETING_ID,
            "user_id": "user-1",
            "user_email": EMAIL,
            "join_time": f"{JOINED} 14:00",
            "leave_time": f"{JOINED} 14:30",
        },
        EXTRACTED,
    )

    case.build(ACTIVITY)
    incremental = _activity(case)
    case.build(ACTIVITY, full_refresh=True)

    assert any(row["person_key"] == GUEST_EMAIL for row in incremental), incremental
    assert incremental == _activity(case)
