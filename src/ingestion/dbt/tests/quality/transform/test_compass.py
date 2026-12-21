"""Two tenants with the same Compass source and component ids stay apart in staging, the last layer Compass reaches.

Compass has no silver or gold consumer yet (no `silver:` tag, no ref to `compass__*` in silver, gold or identity),
so these cases stop at `staging.compass__components`.
"""

from __future__ import annotations

import pytest
from two_tenants import OTHER_TENANT, SOURCE, TENANT, Warehouse

COMPONENT = "ari:cloud:compass:site-1:component/abc/component-1"
MODEL = "compass__components"


def _component(
    case: Warehouse, tenant: str | None, name: str, owner: str, extracted: str = "2026-01-10T00:00:00"
) -> None:
    case.insert(
        "bronze_compass.components",
        tenant,
        {
            "unique_key": f"{tenant}:{SOURCE}:{COMPONENT}",
            "collected_at": "2026-01-10T00:00:00Z",
            "data_source": "insight_compass",
            "component_id": COMPONENT,
            "name": name,
            "slug": name.lower(),
            "component_type": "SERVICE",
            "owner_team_id": owner,
            "labels": f'["{name}"]',
            "links": "[]",
            "event_sources": "[]",
            "relationships": "[]",
            "relationships_truncated": False,
        },
        extracted,
    )


def _components(case: Warehouse) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT insight_tenant_id, component_id, name, owner_team_id, labels FROM staging.compass__components FINAL"
        f" WHERE insight_source_id = '{SOURCE}' ORDER BY insight_tenant_id, name"
    )


def _expected(name: str, owner: str) -> list[dict[str, object]]:
    return [{"component_id": COMPONENT, "name": name, "owner_team_id": owner, "labels": f'["{name}"]'}]


def test_each_tenant_reads_only_its_own_component(case: Warehouse) -> None:
    _component(case, OTHER_TENANT, "Billing", "team-other")
    _component(case, TENANT, "Search", "team-tenant")
    case.build(MODEL)

    assert _components(case) == {
        OTHER_TENANT: _expected("Billing", "team-other"),
        TENANT: _expected("Search", "team-tenant"),
    }


def test_a_newer_extract_of_one_tenant_does_not_replace_the_other_tenants_component(case: Warehouse) -> None:
    _component(case, OTHER_TENANT, "Billing", "team-other", extracted="2026-01-05T00:00:00")
    _component(case, TENANT, "Search", "team-tenant", extracted="2026-01-05T00:00:00")
    case.build(MODEL)
    _component(case, TENANT, "Search v2", "team-tenant-2", extracted="2026-01-12T00:00:00")
    case.build(MODEL)

    assert _components(case) == {
        OTHER_TENANT: _expected("Billing", "team-other"),
        TENANT: _expected("Search v2", "team-tenant-2"),
    }


@pytest.mark.parametrize("tenant", [None, "", "not-a-uuid"], ids=["null", "empty", "not-uuid"])
def test_a_bronze_component_without_a_valid_tenant_fails_the_build(case: Warehouse, tenant: str | None) -> None:
    _component(case, TENANT, "Search", "team-tenant")
    _component(case, tenant, "Billing", "team-other")

    built, log = case.build_status(MODEL)

    assert not built, f"a bronze component with tenant {tenant!r} reached staging"
    assert "not a UUID" in log, log
