"""Calendar meeting hours count the time booked by accepted meetings.

Bronze: the outlook-calendar connector's rows per mailbox and read round: `event`,
`removed` and `read`. Staging keeps accepted meetings and meetings organized with
someone else invited, shown as busy, not cancelled, not all-day and at most eight
hours; overlaps count once and a meeting across midnight is split between the days.
Each finished day takes the newest completed round that covers it, and a covered
day with no meeting is zero. Gold sums the hours.
"""

from __future__ import annotations

import pytest
from insight_datapath.ch_seeder import CHSeeder
from insight_datapath.clickhouse import client
from insight_datapath.dbt_runner import DbtRunner
from insight_datapath.instance import InstanceConfig
from insight_datapath.metric_expect import MetricResponse, approx
from insight_datapath.spec_runner import SpecRun

pytestmark = pytest.mark.fixture

SPEC = "collab_calendar_meeting_hours"

ALICE = "alice@example.com"
BOB = "bob@example.com"
METRIC = "collab.calendar_meeting_hours"
REBUILT_MODELS = "m365__collab_calendar_activity+"

# A later delta of the same round: the event keeps its key, with new times.
MOVED_EVENT_FIELDS = {
    "_airbyte_raw_id": "00000000-0000-0000-0000-000000000016",
    "_airbyte_extracted_at": "2027-01-01T02:00:00",
    "start_time": "2026-12-24T08:00:00.0000000",
    "end_time": "2026-12-24T16:00:00.0000000",
}
SECOND_ROUND = "20270106T020000Z"


def _period(day_from: str, day_to: str, person: str = ALICE) -> dict[str, object]:
    return {
        "url": "/v1/metric-results",
        "method": "POST",
        "body": {
            "entity": {"type": "person", "ids": [person]},
            "period": {"from": day_from, "to": day_to},
            "metrics": [{"metric_key": METRIC, "views": [{"view": "period"}]}],
        },
    }


def _hours(spec: SpecRun, day_from: str, day_to: str, person: str = ALICE) -> MetricResponse:
    r = spec.call(_period(day_from, day_to, person))
    assert r.status == 200, f"should answer 200 for {day_from}..{day_to}"
    return r


def _assert_hours(
    r: MetricResponse, day_from: str, day_to: str, expected: float | None, person: str = ALICE
) -> None:
    row = r.row(METRIC, "period", entity_id=person)
    if expected is None:
        row.equals(value=None)
        return
    row.check(
        "value",
        lambda v: v is not None and float(v) == approx(expected),
        f"{METRIC} for {person} over {day_from}..{day_to} should be {expected}",
    )


@pytest.mark.parametrize(
    ("day_from", "day_to", "expected"),
    [
        pytest.param("2026-12-03", "2026-12-03", None, id="day-before-the-window-stays-empty"),
        pytest.param(
            "2026-12-04",
            "2026-12-04",
            1,
            id="first-window-day-keeps-its-part-of-a-crossing-meeting",
        ),
        pytest.param(
            "2026-12-07", "2026-12-07", 1.5, id="overlaps-count-once-and-unaccepted-adds-nothing"
        ),
        pytest.param(
            "2026-12-08",
            "2026-12-08",
            1,
            id="organized-alone-is-no-meeting-and-a-resent-event-counts-once",
        ),
        pytest.param(
            "2026-12-09", "2026-12-09", 1, id="meeting-across-midnight-counts-its-first-day-part"
        ),
        pytest.param(
            "2026-12-10", "2026-12-10", 1, id="meeting-across-midnight-counts-its-second-day-part"
        ),
        pytest.param(
            "2026-12-11", "2026-12-11", 0, id="event-longer-than-eight-hours-adds-nothing"
        ),
        pytest.param(
            "2026-12-14", "2026-12-14", 0, id="meeting-read-again-as-cancelled-adds-nothing"
        ),
        pytest.param("2026-12-15", "2026-12-15", 3.5, id="meeting-inside-another-counts-once"),
        pytest.param("2026-12-16", "2026-12-16", 8, id="eight-hour-meeting-counts"),
        pytest.param(
            "2026-12-17", "2026-12-17", 1, id="meeting-ending-at-midnight-stays-on-its-day"
        ),
        pytest.param(
            "2026-12-18", "2026-12-18", 0, id="meeting-ending-at-midnight-adds-no-next-day"
        ),
        pytest.param(
            "2026-12-21", "2026-12-21", 0, id="organized-with-unknown-invitees-is-no-meeting"
        ),
        pytest.param(
            "2026-12-22", "2026-12-22", 1, id="sign-in-name-case-does-not-split-the-person"
        ),
        pytest.param(
            "2026-12-30", "2026-12-30", 1, id="last-window-day-keeps-its-part-of-a-crossing-meeting"
        ),
        pytest.param("2026-12-31", "2026-12-31", None, id="day-after-the-window-stays-empty"),
        pytest.param("2026-12-01", "2026-12-31", 20, id="month-total"),
    ],
)
def test_calendar_meeting_hours_count_accepted_booked_time(
    spec: SpecRun, day_from: str, day_to: str, expected: float | None
) -> None:
    _assert_hours(_hours(spec, day_from, day_to), day_from, day_to, expected)


def test_calendar_meeting_hours_views(spec: SpecRun) -> None:
    """Runs before the tests that change bronze. The department holds alice and bob,
    two people under the disclosure pool of five, so the peer view keeps only n."""
    r = spec.call(
        {
            "url": "/v1/metric-results",
            "method": "POST",
            "body": {
                "entity": {"type": "person", "ids": [ALICE]},
                "period": {"from": "2026-12-01", "to": "2026-12-31"},
                "metrics": [
                    {
                        "metric_key": METRIC,
                        "views": [
                            {"view": "peer"},
                            {"view": "timeseries", "bucket": "day"},
                            {"view": "breakdown", "dimensions": ["tool"]},
                        ],
                    }
                ],
            },
        }
    )
    assert r.status == 200

    r.row(METRIC, "peer", entity_id=ALICE).equals(
        target_value=20, p25=None, median=None, p75=None, min=None, max=None, n=2
    )
    r.row(METRIC, "timeseries", entity_id=ALICE).contains(
        points={"bucket_start": "2026-12-16", "value": 8}
    )
    r.row(METRIC, "breakdown", entity_id=ALICE, dimensions={"key": "tool", "value": "m365"}).equals(
        value=20
    )


# INVARIANT: a covered day the newest round leaves without a meeting is an explicit 0, never absent.
BOB_DAYS_AFTER_THE_JAN_6_READ = {
    "2026-12-09": 1.0,
    "2026-12-10": 1.0,
    "2026-12-20": 0.0,
    "2026-12-21": 1.0,
    "2026-12-30": 0.0,
}


def _bob_days(spec: SpecRun) -> dict[str, float | None]:
    found: dict[str, float | None] = {}
    for day in BOB_DAYS_AFTER_THE_JAN_6_READ:
        r = _hours(spec, day, day, BOB)
        items = [item for item in r.items(METRIC, "period") if item.get("entity_id") == BOB]
        value = items[0].get("value") if len(items) == 1 else None
        found[day] = None if value is None else float(value)
    return found


def _bronze_row(instance_cfg: InstanceConfig, unique_key: str) -> dict[str, object]:
    with client(instance_cfg) as connection:
        rows = connection.query(
            "SELECT * FROM bronze_m365.calendar_events FINAL WHERE unique_key = {key:String}",
            parameters={"key": unique_key},
        )
        return next(rows.named_results())


def test_a_removal_and_an_empty_newer_round_empty_their_days_in_any_build(
    spec: SpecRun, instance_cfg: InstanceConfig, ch_seeder: CHSeeder, dbt_runner: DbtRunner
) -> None:
    removed_b2 = {
        **_bronze_row(instance_cfg, "cal-bob-b2"),
        "_airbyte_raw_id": "00000000-0000-0000-0000-000000000102",
        "_airbyte_extracted_at": "2027-01-01T02:00:00",
        "kind": "removed",
        "start_time": None,
        "end_time": None,
    }
    empty_round = {
        **_bronze_row(instance_cfg, "cal-bob-r1-read"),
        "_airbyte_raw_id": "00000000-0000-0000-0000-000000000103",
        "_airbyte_extracted_at": "2027-01-06T02:00:00",
        "unique_key": "cal-bob-r2-read",
        "round_id": SECOND_ROUND,
        "range_start": "2026-12-30",
        "range_end": "2027-02-05",
        "read_on": "2027-01-06",
    }
    ch_seeder.seed_records("bronze_m365", "calendar_events", [removed_b2, empty_round])

    dbt_runner.run(REBUILT_MODELS)
    incremental = _bob_days(spec)
    dbt_runner.run(REBUILT_MODELS, full_refresh=True)
    rebuilt = _bob_days(spec)

    assert incremental == BOB_DAYS_AFTER_THE_JAN_6_READ, f"incremental run: {incremental}"
    assert rebuilt == incremental, (
        f"a full rebuild must match incremental runs: {rebuilt} != {incremental}"
    )


def test_a_moved_event_empties_its_old_day(
    spec: SpecRun, instance_cfg: InstanceConfig, ch_seeder: CHSeeder, dbt_runner: DbtRunner
) -> None:
    _assert_hours(_hours(spec, "2026-12-16", "2026-12-16"), "2026-12-16", "2026-12-16", 8)

    moved = {**_bronze_row(instance_cfg, "cal-alice-e16"), **MOVED_EVENT_FIELDS}
    later_read = {
        **_bronze_row(instance_cfg, "cal-alice-r1-read"),
        "_airbyte_raw_id": "00000000-0000-0000-0000-000000000017",
        "_airbyte_extracted_at": "2027-01-01T02:00:00",
        "read_on": "2027-01-01",
    }
    ch_seeder.seed_records("bronze_m365", "calendar_events", [moved, later_read])
    dbt_runner.run(REBUILT_MODELS)

    _assert_hours(_hours(spec, "2026-12-16", "2026-12-16"), "2026-12-16", "2026-12-16", 0)
    _assert_hours(_hours(spec, "2026-12-24", "2026-12-24"), "2026-12-24", "2026-12-24", 8)
    _assert_hours(_hours(spec, "2026-12-15", "2026-12-15"), "2026-12-15", "2026-12-15", 3.5)
