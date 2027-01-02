"""Which properties the check for a missing collect or ignore decision reports."""

from __future__ import annotations

import json

from conftest import OTHER_TENANT, TENANT, Warehouse

CHECK = "assert_hubspot_properties_have_a_decision"
OLD_SYNC = (1, "2026-01-10T06:00:00")
NEW_SYNC = (2, "2026-01-11T06:00:00")


def _define(
    case: Warehouse,
    sync: tuple[int, str],
    name: str,
    selection: str,
    *,
    tenant: str = TENANT,
    object_type: str = "deals",
    archived: bool = False,
) -> None:
    sync_id, extracted = sync
    case.insert(
        "property_definitions",
        tenant,
        f"{object_type}:{name}",
        {
            "objectType": object_type,
            "name": name,
            "selection": selection,
            "archived": archived,
            "_airbyte_meta": json.dumps({"sync_id": sync_id, "changes": []}),
        },
        extracted,
    )


def _reported(case: Warehouse) -> set[tuple[object, ...]]:
    return {
        (row["insight_tenant_id"], row["object_type"], row["property_name"], row["problem"])
        for row in case.stored_failures(CHECK)
    }


def test_a_live_property_is_reported_until_it_has_a_valid_decision(case: Warehouse) -> None:
    _define(case, NEW_SYNC, "undecided", "unreviewed")
    _define(case, NEW_SYNC, "collected_money", "conflict")
    _define(case, NEW_SYNC, "archived_undecided", "unreviewed", archived=True)
    _define(case, OLD_SYNC, "decided_later", "unreviewed")
    _define(case, NEW_SYNC, "decided_later", "ignored")

    assert _reported(case) == {
        (TENANT, "deals", "undecided", "unreviewed"),
        (TENANT, "deals", "collected_money", "conflict"),
    }


def test_a_property_the_newest_sync_did_not_return_is_not_reported(case: Warehouse) -> None:
    _define(case, OLD_SYNC, "vanished", "unreviewed")
    _define(case, NEW_SYNC, "decided", "collected")

    assert _reported(case) == set()


def test_the_newest_sync_is_judged_per_tenant_and_object_type(case: Warehouse) -> None:
    _define(case, NEW_SYNC, "decided", "collected")
    _define(case, OLD_SYNC, "undecided", "unreviewed", object_type="contacts")
    _define(case, OLD_SYNC, "undecided", "unreviewed", tenant=OTHER_TENANT)

    assert _reported(case) == {
        (TENANT, "contacts", "undecided", "unreviewed"),
        (OTHER_TENANT, "deals", "undecided", "unreviewed"),
    }
