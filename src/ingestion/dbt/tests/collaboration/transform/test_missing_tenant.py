"""A collab bronze row without a valid tenant stops the build instead of reaching silver or gold."""

from __future__ import annotations

from collections.abc import Callable

import pytest
import test_m365
import test_slack
import test_zoom
import test_zulip_proxy
from conftest import EMAIL, GOLD
from two_tenants import TENANT, Warehouse

Write = Callable[[Warehouse, str | None], None]

STREAMS: dict[str, Write] = {
    "m365 reports": lambda case, tenant: test_m365._report(case, tenant, count=1),
    "m365 calendar": lambda case, tenant: test_m365._calendar(case, tenant, hours=1),
    "slack users_details": lambda case, tenant: test_slack._details(case, tenant, 1),
    "slack messages": lambda case, tenant: test_slack._messages(case, tenant, 1),
    "slack users": lambda case, tenant: test_slack._member(case, tenant),
    "zoom meetings and participants": lambda case, tenant: test_zoom._pair(
        case, tenant, "meeting-uuid-1", "10:00", "11:00"
    ),
    "zoom users": lambda case, tenant: test_zoom._user(case, tenant, test_zoom.GUEST, test_zoom.GUEST_EMAIL),
    "zulip messages": lambda case, tenant: test_zulip_proxy._messages(case, tenant, 1),
    "zulip users": lambda case, tenant: test_zulip_proxy._sender(case, tenant),
}


def _valid_tenant_rows(case: Warehouse) -> None:
    """Rows of every stream in a valid tenant, so no model is left out as one over empty bronze."""
    for write in STREAMS.values():
        write(case, TENANT)


@pytest.mark.parametrize("tenant", [None, "", "not-a-uuid"], ids=["null", "empty", "not-uuid"])
@pytest.mark.parametrize("stream", list(STREAMS))
def test_a_bronze_row_without_a_valid_tenant_fails_the_build(case: Warehouse, stream: str, tenant: str | None) -> None:
    _valid_tenant_rows(case)
    STREAMS[stream](case, tenant)

    built, log = case.build_status(GOLD)

    assert not built, f"{stream}: a bronze row with tenant {tenant!r} reached silver ({EMAIL})"
    assert "not a UUID" in log, log
