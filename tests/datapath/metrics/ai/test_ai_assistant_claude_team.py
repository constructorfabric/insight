"""Claude Team chat and Cowork usage reaches the assistant metrics, each counter on its surface.

Bronze: one read of a day's member activity and its envelope. Silver turns each member
row into a chat row and a Cowork row, each only when one of its own counters is above
zero. Gold sums conversations over chat rows and messages over both surfaces, and counts
a day with any row as active. A member with only Claude Code counters is still a member
the envelope counts, and yields no assistant row.
"""

from __future__ import annotations

from typing import Any

import pytest
from insight_datapath.metric_expect import MetricResponse, approx, one, some
from insight_datapath.spec_runner import SpecRun

pytestmark = [pytest.mark.fixture, pytest.mark.shared_dataset]

SPEC = "ai_assistant_claude_team"

ALICE = "alice@example.com"
BOB = "bob@example.com"
CAROL = "carol@example.com"

BY_SURFACE = {"view": "breakdown", "dimensions": ["tool", "surface"]}


def _request(spec: SpecRun, email: str, metrics: list[dict[str, Any]]) -> MetricResponse:
    r = spec.call(
        {
            "url": "/v1/metric-results",
            "method": "POST",
            "body": {
                "entity": {"type": "person", "ids": [email]},
                "period": {"from": "2026-01-01", "to": "2026-01-31"},
                "metrics": metrics,
            },
        }
    )
    assert r.status == 200
    return r


def _on_surface(r: MetricResponse, key: str, email: str, surface: str) -> float:
    claude = some(r.breakdown(key), entity_id=email, dimensions={"key": "tool", "value": "claude"})
    return float(one(claude, dimensions={"key": "surface", "value": surface})["value"])


def test_chats_land_on_the_chat_surface_as_conversations(spec: SpecRun) -> None:
    """alice's 4 chats are her conversations; the re-synced row does not double them."""
    r = _request(
        spec,
        ALICE,
        [
            {
                "metric_key": "ai.chat_assistant_conversations",
                "views": [{"view": "period"}, BY_SURFACE],
            }
        ],
    )

    r.row("ai.chat_assistant_conversations", "period", entity_id=ALICE).equals(value=4)
    assert _on_surface(r, "ai.chat_assistant_conversations", ALICE, "chat") == approx(4.0)


def test_messages_sum_chat_and_cowork_each_on_its_surface(spec: SpecRun) -> None:
    """alice's 20 chat messages and 7 Cowork messages serve 27, split by surface."""
    r = _request(
        spec,
        ALICE,
        [
            {
                "metric_key": "ai.assistant_messages",
                "views": [{"view": "period"}, {"view": "timeseries", "bucket": "day"}, BY_SURFACE],
            }
        ],
    )

    r.row("ai.assistant_messages", "period", entity_id=ALICE).equals(value=27)
    points = one(r.series("ai.assistant_messages"), entity_id=ALICE)["points"]
    assert float(one(points, bucket_start="2026-01-05")["value"]) == approx(27.0)
    assert _on_surface(r, "ai.assistant_messages", ALICE, "chat") == approx(20.0)
    assert _on_surface(r, "ai.assistant_messages", ALICE, "cowork") == approx(7.0)


def test_a_cowork_only_member_serves_cowork_messages_and_no_conversation(spec: SpecRun) -> None:
    """bob used Cowork only: 3 messages on the cowork surface, no chat conversation."""
    r = _request(
        spec,
        BOB,
        [
            {"metric_key": "ai.assistant_messages", "views": [{"view": "period"}, BY_SURFACE]},
            {"metric_key": "ai.chat_assistant_conversations", "views": [{"view": "period"}]},
        ],
    )

    r.row("ai.assistant_messages", "period", entity_id=BOB).equals(value=3)
    assert _on_surface(r, "ai.assistant_messages", BOB, "cowork") == approx(3.0)
    r.row("ai.chat_assistant_conversations", "period", entity_id=BOB).equals(value=None)


@pytest.mark.parametrize(
    ("email", "days"),
    [
        pytest.param(ALICE, 1, id="two surfaces on one day are one active day"),
        pytest.param(BOB, 1, id="a Cowork-only day is an active day"),
        pytest.param(CAROL, None, id="a Code-only member yields no assistant row"),
    ],
)
def test_active_days_count_a_day_with_any_assistant_row(
    spec: SpecRun, email: str, days: int | None
) -> None:
    r = _request(spec, email, [{"metric_key": "ai.active_days", "views": [{"view": "period"}]}])

    r.row("ai.active_days", "period", entity_id=email).equals(value=days)
