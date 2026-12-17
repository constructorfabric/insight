"""AI cost of two tenants with the same source, account and invoice ids stays apart from bronze to gold."""

from __future__ import annotations

from collections.abc import Callable
from decimal import Decimal

import ai_rows
import pytest
from two_tenants import OTHER_TENANT, TENANT, TENANTS, Warehouse

GOLD = "+ai_cost_metric_observations"


def price_credits(case: Warehouse, tenant: str, minor_units: int) -> None:
    case.client.insert(
        "config.ai_credit_pricing",
        [[tenant, "", "chatgpt_team", Decimal(minor_units), "USD", Decimal(1)]],
        column_names=[
            "insight_tenant_id",
            "insight_source_id",
            "source",
            "credit_price_minor_units",
            "billed_currency",
            "native_minor_to_usd_cents_rate",
        ],
    )


def gold_cost(case: Warehouse, measure: str) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT insight_tenant_id, entity_id, round(sum(value), 2) AS usd FROM insight.ai_cost_metric_observations"
        f" WHERE measure_key = '{measure}' GROUP BY insight_tenant_id, entity_id ORDER BY insight_tenant_id"
    )


def test_each_tenant_prices_its_credits_with_its_own_price_only(case: Warehouse) -> None:
    ai_rows.chatgpt_codex(case, OTHER_TENANT, 3)
    ai_rows.chatgpt_codex(case, TENANT, 7)
    ai_rows.chatgpt_codex(case, TENANT, 5, day="2026-03-11")
    case.build("+class_ai_credit_usage")
    price_credits(case, TENANT, 3)
    case.build(GOLD)

    assert gold_cost(case, "daily_extra_usage_usd") == {
        OTHER_TENANT: [],
        TENANT: [{"entity_id": ai_rows.EMAIL, "usd": 0.36}],
    }

    price_credits(case, OTHER_TENANT, 2)
    case.build("ai_cost_metric_evidence ai_cost_metric_observations")

    assert gold_cost(case, "daily_extra_usage_usd") == {
        OTHER_TENANT: [{"entity_id": ai_rows.EMAIL, "usd": 0.06}],
        TENANT: [{"entity_id": ai_rows.EMAIL, "usd": 0.36}],
    }


def test_each_tenant_reads_only_its_own_extra_usage(case: Warehouse) -> None:
    ai_rows.claude_team_overage(case, OTHER_TENANT, 1200)
    ai_rows.claude_team_overage(case, TENANT, 3400)
    case.build(GOLD)

    staging = case.by_tenant(
        "SELECT insight_tenant_id, account_id, used_amount_cents FROM silver.class_ai_overage FINAL ORDER BY insight_tenant_id"
    )

    assert staging == {
        OTHER_TENANT: [{"account_id": ai_rows.USER, "used_amount_cents": 1200}],
        TENANT: [{"account_id": ai_rows.USER, "used_amount_cents": 3400}],
    }
    assert gold_cost(case, "extra_usage_usd") == {
        OTHER_TENANT: [{"entity_id": ai_rows.EMAIL, "usd": 12.0}],
        TENANT: [{"entity_id": ai_rows.EMAIL, "usd": 34.0}],
    }


def test_an_invoice_of_another_tenant_does_not_price_this_tenants_seat(case: Warehouse) -> None:
    for tenant in TENANTS:
        ai_rows.claude_team_overage(case, tenant, 100)
    ai_rows.claude_team_invoice(case, TENANT, 2500)
    case.build(GOLD)

    assert gold_cost(case, "seat_cost_usd") == {OTHER_TENANT: [], TENANT: [{"entity_id": ai_rows.EMAIL, "usd": 25.0}]}


def test_each_tenant_prices_its_seat_with_its_own_invoice(case: Warehouse) -> None:
    for tenant, cents in ((OTHER_TENANT, 3000), (TENANT, 2500)):
        ai_rows.claude_team_overage(case, tenant, 100)
        ai_rows.claude_team_invoice(case, tenant, cents)
    case.build(GOLD)

    invoices = case.by_tenant(
        "SELECT insight_tenant_id, invoice_id, seat_unit_cents FROM silver.class_ai_invoice FINAL ORDER BY insight_tenant_id"
    )

    assert invoices == {
        OTHER_TENANT: [{"invoice_id": "in_1", "seat_unit_cents": 3000}],
        TENANT: [{"invoice_id": "in_1", "seat_unit_cents": 2500}],
    }
    assert gold_cost(case, "seat_cost_usd") == {
        OTHER_TENANT: [{"entity_id": ai_rows.EMAIL, "usd": 30.0}],
        TENANT: [{"entity_id": ai_rows.EMAIL, "usd": 25.0}],
    }


COST_STREAMS: dict[str, tuple[Callable[..., None], str, str]] = {
    "claude-team-overage": (
        lambda case, tenant, extracted: ai_rows.claude_team_overage(case, tenant, 100, extracted=extracted),
        "class_ai_overage",
        "account_id",
    ),
    "claude-team-overage-daily": (
        lambda case, tenant, extracted: ai_rows.claude_team_overage(case, tenant, 100, extracted=extracted),
        "class_ai_overage_daily",
        "account_id",
    ),
    "claude-team-invoices": (
        lambda case, tenant, extracted: ai_rows.claude_team_invoice(case, tenant, 2500, extracted=extracted),
        "class_ai_invoice",
        "invoice_id",
    ),
    "chatgpt-team-credits": (
        lambda case, tenant, extracted: ai_rows.chatgpt_codex(case, tenant, 2, day=extracted[:10], extracted=extracted),
        "class_ai_credit_usage",
        "email",
    ),
}
cost_streams = pytest.mark.parametrize(
    ("write", "silver", "column"), list(COST_STREAMS.values()), ids=list(COST_STREAMS)
)


@cost_streams
def test_a_tenant_still_reaches_silver_with_cost_rows_older_than_another_tenants_watermark(
    case: Warehouse, write: Callable[..., None], silver: str, column: str
) -> None:
    write(case, TENANT, "2026-03-20T00:00:00")
    case.build(GOLD)
    write(case, OTHER_TENANT, "2025-12-15T00:00:00")
    case.build(GOLD)

    found = case.by_tenant(
        f"SELECT insight_tenant_id, {column} AS id FROM silver.{silver} FINAL ORDER BY insight_tenant_id"
    )

    assert {tenant: len(rows) for tenant, rows in found.items()} == {OTHER_TENANT: 1, TENANT: 1}, found


@pytest.mark.parametrize("tenant", [None, "", "not-a-uuid"], ids=["null", "empty", "not-uuid"])
@cost_streams
def test_a_cost_row_without_a_valid_tenant_fails_the_build(
    case: Warehouse, write: Callable[..., None], silver: str, column: str, tenant: str | None
) -> None:
    write(case, TENANT, "2026-03-20T00:00:00")
    write(case, tenant, "2026-03-20T00:00:00")

    built, log = case.build_status(GOLD)

    assert not built, f"{silver}: a bronze row with tenant {tenant!r} reached silver"
    assert "not a UUID" in log, log
