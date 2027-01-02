from __future__ import annotations

import uuid
from contextlib import ExitStack
from typing import Any

import pytest
from insight_stand import Manifest, PersonaSession, v3_path

from .scoring_admin import ScoringAdmin, scoring_admin

pytestmark = [
    pytest.mark.requires_v3_core,
    pytest.mark.requires_seed("admin_operator", "dev_lead", "development_ic"),
]

SCORING = v3_path("/v1/scoring")
CONFIG = v3_path("/v1/scoring/config")


def _person(body: dict, person_id: str) -> dict:
    matches = [row for row in body["people"] if row["person_id"] == person_id]
    assert matches, body["people"]
    return matches[0]


def _read(session: PersonaSession, params: dict[str, str] | None = None) -> dict:
    response = session.client.get(SCORING, params=params)
    assert response.status_code == 200, response.text[:400]
    return response.json()


@pytest.fixture(scope="module")
def admin(admin_operator_session: PersonaSession) -> ScoringAdmin:
    return scoring_admin(admin_operator_session)


def _restored(admin: ScoringAdmin) -> ExitStack:
    restore = ExitStack()
    restore.callback(admin.call, "recalculate_scores")
    return restore


def _config(session: PersonaSession, role_id: str) -> dict:
    response = session.client.get(CONFIG, params={"role": role_id})
    assert response.status_code == 200, response.text[:400]
    return response.json()["config"]


def _formula_metrics(body: dict) -> list[tuple[Any, ...]]:
    return [
        (
            pillar["name"],
            pillar["weight"],
            [
                (metric["metric_id"], metric["weight"], metric["better"], metric["source"])
                for metric in pillar["metrics"]
            ],
        )
        for pillar in body["pillars"]
    ]


@pytest.mark.reliability
def test_an_additional_role_is_on_the_profile_and_no_main_role_is_not_scored(
    admin: ScoringAdmin,
    lead_session: PersonaSession,
    stand_manifest: Manifest,
) -> None:
    manager = admin.role_id("Manager")
    lead = stand_manifest.fixture("dev_lead").uuid
    cleared = stand_manifest.fixture("development_ic").uuid

    with _restored(admin) as restore:
        restore.callback(admin.drop_additional_role, lead, manager)
        admin.call("add_person_additional_role", {"person_id": lead, "role_id": manager})
        restore.callback(admin.send_back_to_rule, cleared)
        admin.call("set_person_main_role", {"person_id": cleared, "role_id": None})
        published = admin.call("recalculate_scores")
        assert published["run_id"], published

        listing = _read(lead_session)
        assert _person(listing, lead)["main_role"]["id"] == admin.role_id("IC")

        marked = _person(_read(lead_session, {"role": manager}), lead)
        assert marked["is_additional"] is True, marked

        additional = _read(lead_session, {"person": lead})["additional_roles"]
        assert any(role["id"] == manager for role in additional), additional

        profile = _read(lead_session, {"person": cleared})
        assert profile["person"]["scored"] is False, profile


@pytest.mark.reliability
def test_removing_an_additional_role_closes_its_row_and_takes_it_off_the_profile(
    admin: ScoringAdmin,
    lead_session: PersonaSession,
    stand_manifest: Manifest,
) -> None:
    manager = admin.role_id("Manager")
    lead = stand_manifest.fixture("dev_lead").uuid

    with _restored(admin) as restore:
        restore.callback(admin.drop_additional_role, lead, manager)
        admin.call("add_person_additional_role", {"person_id": lead, "role_id": manager})
        admin.call("recalculate_scores")
        held = _read(lead_session, {"person": lead})["additional_roles"]
        assert any(role["id"] == manager for role in held), held

        admin.call("remove_person_additional_role", {"person_id": lead, "role_id": manager})
        admin.call("recalculate_scores")

        rows = admin.call("list_person_roles", {"person_id": lead})["rows"]
        manager_rows = [
            row for row in rows if row["kind"] == "additional" and row["role_id"] == manager
        ]
        assert manager_rows, rows
        assert all(row["valid_to"] for row in manager_rows), manager_rows

        gone = _read(lead_session, {"person": lead})["additional_roles"]
        assert all(role["id"] != manager for role in gone), gone

        peers = _read(lead_session, {"role": manager})["people"]
        assert all(row["person_id"] != lead for row in peers), peers


@pytest.mark.reliability
def test_a_manager_is_scored_with_the_ic_metrics(
    admin: ScoringAdmin,
    lead_session: PersonaSession,
    stand_manifest: Manifest,
) -> None:
    manager = admin.role_id("Manager")
    ic = admin.role_id("IC")
    lead = stand_manifest.fixture("dev_lead").uuid
    ic_metrics = _formula_metrics(_config(lead_session, ic))

    assert ic_metrics, ic_metrics
    assert _formula_metrics(_config(lead_session, manager)) == ic_metrics

    with _restored(admin) as restore:
        restore.callback(admin.drop_additional_role, lead, manager)
        admin.call("add_person_additional_role", {"person_id": lead, "role_id": manager})
        admin.call("recalculate_scores")

        held = _person(_read(lead_session, {"role": manager}), lead)
        assert held["scored"] is True, held
        assert held["is_additional"] is True, held

        profile = _read(lead_session, {"person": lead, "role": manager})["person"]
        scored_with = [
            [metric["metric_id"] for metric in pillar["metrics"]] for pillar in profile["pillars"]
        ]
        assert scored_with == [[metric[0] for metric in pillar[2]] for pillar in ic_metrics]


@pytest.mark.reliability
def test_renaming_a_role_keeps_the_person_and_deleting_it_clears_the_main_role(
    admin: ScoringAdmin,
    lead_session: PersonaSession,
    stand_manifest: Manifest,
) -> None:
    person = stand_manifest.fixture("development_ic").uuid
    suffix = uuid.uuid4().hex[:8]

    with _restored(admin) as restore:
        restore.callback(admin.send_back_to_rule, person)
        role_id = admin.call("create_role", {"name": f"Example role {suffix}"})["id"]
        restore.callback(admin.delete_role_if_present, role_id)
        admin.call("set_person_main_role", {"person_id": person, "role_id": role_id})
        new_name = f"Example renamed {suffix}"
        renamed = admin.call("update_role", {"role_id": role_id, "name": new_name})
        assert renamed["name"] == new_name
        admin.call("recalculate_scores")

        before = _read(lead_session, {"person": person})
        assert before["main_role"]["name"] == new_name, before

        admin.call("delete_role", {"role_id": role_id})
        admin.call("recalculate_scores")
        after = _read(lead_session, {"person": person})
        assert after["person"]["scored"] is False, after
        assert after["main_role"] is None, after
