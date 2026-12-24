"""AI assistant messages: a Claude Team read whose page walk is not proven whole never
becomes that day's state, a rejected read never costs a day an earlier read served, and
the connector checks report what was held back or served short.

Bronze: per-member daily rows, plus one envelope per page of each read carrying the page,
`has_more`, `total`, `truncated` and the members that page returned. Silver admits a read's
rows only when its pages run 1..n ending on has_more false, report one total, none is
truncated, every row has an identity (account_uuid, else email), and its distinct members equal the members its
pages returned. Gold sums what silver admitted, so a day with no admitted read serves
nothing.
"""

from __future__ import annotations

from typing import Any

import pytest
from insight_datapath import clickhouse
from insight_datapath.ch_seeder import CHSeeder
from insight_datapath.dbt_runner import DbtRunner
from insight_datapath.instance import InstanceConfig
from insight_datapath.metric_expect import MetricResponse, approx, one
from insight_datapath.spec_runner import SpecRun
from insight_datapath.tracked_models import TrackedModels

pytestmark = [pytest.mark.fixture, pytest.mark.own_tenant]

SPEC = "ai_assistant_claude_team_incomplete_read"

ALICE = "alice@example.com"
BOB = "bob@example.com"

READ_CHECK = "assert_ai_assistant_usage_read_was_complete"
SHORTFALL_CHECK = "assert_ai_assistant_usage_vendor_counts_are_served"
SILENCE_CHECK = "assert_ai_assistant_usage_stream_not_silent"

ALICE_DAYS = [
    ("2026-11-15", 1.0, "a whole read is admitted"),
    ("2026-11-16", 0.0, "a walk whose last stored page says has_more is rejected"),
    ("2026-11-17", 4.0, "a one-sided re-read with no envelope leaves the sound read standing"),
    ("2026-11-18", 0.0, "a read whose page says truncated is rejected"),
    ("2026-11-19", 32.0, "a vendor shortfall is not the walk's and is admitted"),
    ("2026-11-20", 0.0, "a read whose total changed between pages is rejected"),
    ("2026-11-21", 0.0, "a read that repeated a member across pages is rejected"),
    ("2026-11-23", 256.0, "a rejected re-read of the same members leaves the sound read standing"),
    (
        "2026-11-24",
        0.0,
        "a read with a member row that has neither account_uuid nor email is rejected",
    ),
    ("2026-11-25", 0.0, "member rows with no envelope are rejected"),
    (
        "2026-11-26",
        8192.0,
        "the newer of two admitted reads is served, not the rejected one after it",
    ),
    ("2026-11-28", 32768.0, "members without an account_uuid are identified by email"),
]

BOB_DAYS = [
    ("2026-11-15", 1.0, "a whole read is admitted"),
    ("2026-11-19", 4.0, "a vendor shortfall is not the walk's and is admitted"),
    ("2026-11-20", 0.0, "a read whose total changed between pages is rejected"),
    ("2026-11-23", 16.0, "a rejected re-read of the same members leaves the sound read standing"),
    ("2026-11-26", 128.0, "a member only the newer admitted read holds is served from it"),
    ("2026-11-27", 512.0, "a newer admitted read that returns no one leaves the member served"),
    ("2026-11-28", 1024.0, "members without an account_uuid are identified by email"),
]


def _messages_by_day(spec: SpecRun, email: str) -> MetricResponse:
    r = spec.call(
        {
            "url": "/v1/metric-results",
            "method": "POST",
            "body": {
                "entity": {"type": "person", "ids": [email]},
                "period": {"from": "2026-11-01", "to": "2026-11-30"},
                "metrics": [
                    {
                        "metric_key": "ai.assistant_messages",
                        "views": [{"view": "period"}, {"view": "timeseries", "bucket": "day"}],
                    }
                ],
            },
        }
    )
    assert r.status == 200
    return r


def _served_on(points: list[dict[str, Any]], day: str) -> float:
    return sum(float(p["value"] or 0) for p in points if p["bucket_start"] == day)


def _assert_days(r: MetricResponse, email: str, days: list[tuple[str, float, str]]) -> None:
    points = one(r.series("ai.assistant_messages"), entity_id=email)["points"]
    for day, expected, rule in days:
        assert _served_on(points, day) == approx(expected), f"{rule}: {day} should serve {expected}"


def _silver_rows(instance_cfg: InstanceConfig, tenant: str) -> list[tuple[Any, ...]]:
    rows = clickhouse.query(
        instance_cfg,
        "SELECT email, toString(day), surface, message_count FROM silver.class_ai_assistant_usage FINAL"
        f" WHERE source = 'claude_team' AND insight_tenant_id = '{tenant}'"
        " ORDER BY email, day, surface",
    )
    return [tuple(row) for row in rows]


def test_only_admitted_reads_reach_the_window(spec: SpecRun) -> None:
    """alice's chat window is 1 + 4 + 32 + 256 + 8192 + 32768: every other day's read was
    rejected, and Nov 26 serves the newer of its two admitted reads."""
    r = _messages_by_day(spec, ALICE)
    r.row("ai.assistant_messages", "period", entity_id=ALICE).equals(value=41253)
    _assert_days(r, ALICE, ALICE_DAYS)


def test_each_read_of_a_day_is_judged_on_its_own_pages(spec: SpecRun) -> None:
    """bob's Cowork window is 1 + 4 + 16 + 128 + 512 + 1024: the rejected re-read of Nov 23
    does not replace the whole read before it."""
    r = _messages_by_day(spec, BOB)
    r.row("ai.assistant_messages", "period", entity_id=BOB).equals(value=1685)
    _assert_days(r, BOB, BOB_DAYS)


def test_the_read_check_reports_only_days_no_read_of_which_was_admitted(
    spec: SpecRun, dbt_runner: DbtRunner, instance_cfg: InstanceConfig
) -> None:
    """A withheld day names its newest read's verdict. Every day with an admitted read goes
    unreported here, a vendor shortfall included."""
    dbt_runner.build(READ_CHECK)

    rows = clickhouse.query(
        instance_cfg,
        "SELECT toString(day), read_id, members_the_pages_returned, members_the_read_stored,"
        f" members_the_vendor_counted, verdict FROM dbt_test__audit.{READ_CHECK}"
        f" WHERE insight_tenant_id = '{spec.tenant}' ORDER BY day",
    )

    assert [tuple(row) for row in rows] == [
        ("2026-11-16", 16, 2, 2, 3, "incomplete"),
        ("2026-11-18", 19, 1, 1, 1, "truncated"),
        ("2026-11-20", 21, 2, 2, 3, "moving"),
        ("2026-11-21", 22, 2, 1, 2, "mismatched"),
        ("2026-11-24", 26, 2, 1, 2, "unidentified"),
        ("2026-11-25", 27, None, 1, None, "unreferenced"),
    ]


def test_the_shortfall_check_reports_served_days_short_of_the_vendor_count(
    spec: SpecRun, dbt_runner: DbtRunner, instance_cfg: InstanceConfig
) -> None:
    """Judged against what the day serves. Nov 19 serves two of the three counted and Nov 22
    none of two. Nov 27's newer admitted read returns no one, but bob stays served from
    the older one, so the day is no shortfall."""
    dbt_runner.build(SHORTFALL_CHECK)

    rows = clickhouse.query(
        instance_cfg,
        "SELECT toString(day), newest_admitted_read, members_served, members_the_vendor_counted"
        f" FROM dbt_test__audit.{SHORTFALL_CHECK} WHERE insight_tenant_id = '{spec.tenant}'"
        " ORDER BY day",
    )

    assert [tuple(row) for row in rows] == [("2026-11-19", 20, 2, 3), ("2026-11-22", 23, 0, 2)]


def test_the_silence_check_reports_an_instance_with_a_roster_and_no_member_activity(
    spec: SpecRun, dbt_runner: DbtRunner, instance_cfg: InstanceConfig
) -> None:
    """claude-team-silent reads its roster and no member activity; claude-team-test stored
    an envelope two days before its roster read."""
    dbt_runner.build(SILENCE_CHECK)

    rows = clickhouse.query(
        instance_cfg,
        f"SELECT insight_source_id FROM dbt_test__audit.{SILENCE_CHECK}"
        f" WHERE insight_tenant_id = '{spec.tenant}'",
    )

    assert [row[0] for row in rows] == ["claude-team-silent"]


def test_a_full_rebuild_after_a_bronze_merge_serves_the_same_days(
    spec: SpecRun, ch_seeder: CHSeeder, dbt_runner: DbtRunner, instance_cfg: InstanceConfig
) -> None:
    """Every read keeps its own bronze rows, so a merge leaves the sound read of Nov 23
    beside the rejected one and both admitted reads of Nov 26 beside each other, and
    rebuilding staging and silver from bronze serves what the incremental runs served:
    the newer admitted value, never the older one or the rejected one."""
    served = _silver_rows(instance_cfg, spec.tenant)
    assert {(ALICE, "2026-11-23", "chat", 256), (ALICE, "2026-11-26", "chat", 8192)} <= set(
        served
    ), served

    clickhouse.execute(
        instance_cfg, "OPTIMIZE TABLE bronze_claude_team.claude_team_member_activity FINAL"
    )
    clickhouse.execute(
        instance_cfg, "OPTIMIZE TABLE bronze_claude_team.claude_team_member_activity_org FINAL"
    )
    TrackedModels(dbt_runner, ch_seeder).run(
        ["claude_team__ai_assistant_usage", "class_ai_assistant_usage"], full_refresh=True
    )

    assert _silver_rows(instance_cfg, spec.tenant) == served
