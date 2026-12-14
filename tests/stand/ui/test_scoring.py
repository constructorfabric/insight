from __future__ import annotations

import importlib.util
import re
import uuid
from collections.abc import Callable
from contextlib import ExitStack
from datetime import date, datetime, timedelta
from pathlib import Path
from typing import Any

import pytest
from insight_stand import ApiClient, Manifest, PersonaSession, v3_path
from playwright.sync_api import Page, expect

from .pages.portal_shell import PortalShell

_ADMIN_PATH = Path(__file__).resolve().parents[1] / "api" / "v3" / "scoring_admin.py"
_admin_spec = importlib.util.spec_from_file_location("scoring_admin", _ADMIN_PATH)
assert _admin_spec is not None and _admin_spec.loader is not None
_admin = importlib.util.module_from_spec(_admin_spec)
_admin_spec.loader.exec_module(_admin)
scoring_admin = _admin.scoring_admin

pytestmark = [
    pytest.mark.reliability,
    pytest.mark.requires_v3_core,
    pytest.mark.requires_seed("admin_operator", "dev_lead", "development_ic"),
]

RUNS = v3_path("/v1/scoring/runs")
MONTHS = ("Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sept?", "Oct", "Nov", "Dec")


def _publish(admin: PersonaSession) -> None:
    client = ApiClient(
        base_url=admin.client.base_url,
        session=admin.client.session,
        timeout_s=180.0,
    )
    response = client.post(RUNS, json_body={})
    assert response.status_code == 200, f"status={response.status_code} {response.text[:400]}"


def _make_a_visible_manager(
    admin: Any, manifest: Manifest, restore: ExitStack, *, besides: set[str]
) -> None:
    lead = manifest.fixture("dev_lead")
    person = next(
        p.uuid
        for p in manifest.personas
        if p.team == lead.team and p.role == "ic" and p.uuid not in besides
    )
    manager = admin.role_id("Manager")
    restore.callback(admin.send_back_to_rule, person)
    admin.call("set_person_main_role", {"person_id": person, "role_id": manager})


def _window_pattern(first: str, end_exclusive: str) -> re.Pattern[str]:
    start = date.fromisoformat(first)
    last = date.fromisoformat(end_exclusive) - timedelta(days=1)
    with_year = not start.year == last.year == datetime.now().astimezone().year

    def part(day: date) -> str:
        year = f" {day.year}" if with_year else ""
        return f"{day.day} {MONTHS[day.month - 1]}{year}"

    return re.compile(f"(?<!\\d){part(start)} \u2013 {part(last)}")


def test_the_list_opens_a_profile_and_the_records_dialog(
    session_for: Callable[[str], PersonaSession],
    browser_page_for: Callable[[str], Page],
    stand_manifest: Manifest,
) -> None:
    operator = session_for("admin_operator")
    admin = scoring_admin(operator)
    lead = session_for("dev_lead")
    besides = {lead.person.uuid, stand_manifest.fixture("development_ic").uuid}
    with ExitStack() as restore:
        restore.callback(_publish, operator)
        restore.callback(admin.call, "recalculate_scores")
        _make_a_visible_manager(admin, stand_manifest, restore, besides=besides)
        admin.call("recalculate_scores")
        _publish(operator)
        _walk_the_list_to_a_profile_and_its_records(browser_page_for("dev_lead"), lead)


def _walk_the_list_to_a_profile_and_its_records(page: Page, lead: PersonaSession) -> None:
    PortalShell(page).go(f"/people/{lead.person.uuid}/team/score")

    expect(page.get_by_role("heading", name="Work profiles")).to_be_visible()
    expect(page.get_by_role("tab", name="All")).to_be_visible()
    expect(page.get_by_role("tab", name="IC")).to_be_visible()
    expect(page.get_by_role("tab", name="Manager")).to_be_visible()

    page.get_by_role("tab", name="IC").click()
    expect(page).to_have_url(re.compile(r"[?&]role="))

    page.get_by_role("tab", name="All").click()
    page.get_by_role("button", name=lead.person.display_name).click()
    expect(
        page.get_by_role(
            "heading",
            name=re.compile(rf"Work profile · {re.escape(lead.person.display_name)} · IC"),
        )
    ).to_be_visible()
    expect(page.get_by_text("Main role")).to_have_count(0)

    page.get_by_role("button", name="Delivery").click()
    page.get_by_role("button", name=re.compile(r"^Records behind ")).first.click()
    expect(page.get_by_role("dialog")).to_be_visible()
    expect(page.get_by_text("Search records")).to_have_count(0)


def test_an_additional_role_is_a_button_and_a_cleared_role_is_not_scored(
    session_for: Callable[[str], PersonaSession],
    browser_page_for: Callable[[str], Page],
    stand_manifest: Manifest,
) -> None:
    operator = session_for("admin_operator")
    admin = scoring_admin(operator)
    lead = session_for("dev_lead")
    cleared = stand_manifest.fixture("development_ic").uuid
    manager = admin.role_id("Manager")
    reviewer_name = f"Reviewer {uuid.uuid4().hex[:6]}"

    with ExitStack() as restore:
        restore.callback(admin.call, "recalculate_scores")
        restore.callback(admin.send_back_to_rule, cleared)
        restore.callback(admin.drop_additional_role, lead.person.uuid, manager)
        reviewer = admin.call("create_role", {"name": reviewer_name})
        restore.callback(admin.delete_role_if_present, reviewer["id"])
        config = operator.client.get(v3_path("/v1/scoring/config"))
        assert config.status_code == 200, config.text[:400]
        document = config.json()["config"]
        for pillar, weight in zip(document["pillars"], (80, 10, 10), strict=True):
            pillar["weight"] = weight
        saved = operator.client.put(
            v3_path("/v1/scoring/config"),
            params={"role": reviewer["id"]},
            json_body=document,
        )
        assert saved.status_code == 200, saved.text[:400]
        admin.call(
            "add_person_additional_role",
            {"person_id": lead.person.uuid, "role_id": manager},
        )
        admin.call(
            "add_person_additional_role",
            {"person_id": lead.person.uuid, "role_id": reviewer["id"]},
        )
        admin.call("set_person_main_role", {"person_id": cleared, "role_id": None})
        _make_a_visible_manager(admin, stand_manifest, restore, besides={lead.person.uuid, cleared})
        admin.call("recalculate_scores")
        detail = lead.client.get(v3_path("/v1/scoring"), params={"person": lead.person.uuid})
        assert detail.status_code == 200, detail.text[:400]
        by_name = {role["name"]: role for role in detail.json()["additional_roles"]}
        assert by_name["Manager"]["id"] != by_name[reviewer_name]["id"]
        assert by_name["Manager"]["score"] != by_name[reviewer_name]["score"], by_name
        listing = lead.client.get(v3_path("/v1/scoring"))
        assert listing.status_code == 200, listing.text[:400]
        cleared_name = next(
            row["name"] for row in listing.json()["people"] if row["person_id"] == cleared
        )

        page = browser_page_for("dev_lead")
        PortalShell(page).go(f"/people/{lead.person.uuid}/team/score")
        page.get_by_role("tab", name="Manager").click()
        filtered = lead.client.get(v3_path("/v1/scoring"), params={"role": manager})
        assert filtered.status_code == 200, filtered.text[:400]
        lead_row = next(
            row for row in filtered.json()["people"] if row["person_id"] == lead.person.uuid
        )
        assert lead_row["is_additional"] is True, lead_row
        main_role = (lead_row["main_role"] or {}).get("name", "—")
        assert main_role != "Manager", lead_row
        expect(page.get_by_role("columnheader", name="Main role")).to_be_visible()
        row = page.get_by_role("row").filter(has_text=lead.person.display_name)
        expect(row.get_by_role("cell").nth(1)).to_have_text(main_role)

        page.get_by_role("tab", name="All").click()
        page.get_by_role("button", name=lead.person.display_name).click()
        expect(
            page.get_by_role(
                "heading",
                name=re.compile(rf"Work profile · {re.escape(lead.person.display_name)} · IC"),
            )
        ).to_be_visible()
        window = _window_pattern(detail.json()["from"], detail.json()["to"])
        expect(page.get_by_text(window)).to_be_visible()
        expect(page.get_by_role("heading", name="Additional roles")).to_be_visible()
        manager_button = page.get_by_role("button", name="Open the Manager role profile")
        expect(manager_button).to_be_visible()
        expect(manager_button).to_contain_text(re.compile(r"Manager · \d+ · "))
        reviewer_button = page.get_by_role("button", name=f"Open the {reviewer_name} role profile")
        expect(reviewer_button).to_be_visible()
        expect(reviewer_button).to_contain_text(re.compile(rf"{re.escape(reviewer_name)} · \d+ · "))
        manager_score = manager_button.inner_text().split("·")[1].strip()
        reviewer_score = reviewer_button.inner_text().split("·")[1].strip()
        assert manager_score != reviewer_score, (
            manager_button.inner_text(),
            reviewer_button.inner_text(),
        )
        manager_button.focus()
        page.keyboard.press("Enter")
        expect(
            page.get_by_role(
                "heading",
                name=re.compile(rf"Work profile · {re.escape(lead.person.display_name)} · Manager"),
            )
        ).to_be_visible()
        expect(page.get_by_role("heading", name="Other roles")).to_be_visible()
        main_role = page.get_by_role("button", name="Open the IC role profile")
        expect(main_role).to_contain_text(re.compile(r"IC · \d+ · .+ · Main"))
        other = page.get_by_role("button", name=f"Open the {reviewer_name} role profile")
        expect(other).to_contain_text(re.compile(rf"{re.escape(reviewer_name)} · \d+ · "))
        main_role.click()
        expect(page.get_by_role("heading", name=re.compile(r" · IC$"))).to_be_visible()

        page.get_by_role("button", name="← All profiles").click()
        page.get_by_role("button", name=cleared_name).click()
        expect(page.get_by_text("Not scored")).to_be_visible()
        expect(page.get_by_text("No main role, or this role has no formula.")).to_be_visible()
