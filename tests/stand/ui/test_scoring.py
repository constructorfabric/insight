"""Work profile journeys that only the rendered page can show.

Why this is a browser test and not an API test, measured on this stand:
GET /v1/scoring and GET /v1/scoring?person= each contain the sentence
"n/a gives no score" 0 times, "No value stays" 0 times, "(was " 0 times,
and "Nothing to measure" 0 times. The rule sentences, the n/a tooltip,
and "(was N%)" exist only in the SPA locale and appear after the profile
renders.
"""

from __future__ import annotations

import copy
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
    pytest.mark.requires_seed("admin_operator", "ceo", "dev_lead", "development_ic"),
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


def test_a_reader_with_no_reports_opens_the_own_work_profile_from_the_menu(
    session_for: Callable[[str], PersonaSession],
    browser_page_for: Callable[[str], Page],
) -> None:
    operator = session_for("admin_operator")
    reader = session_for("development_ic")
    _publish(operator)
    page = browser_page_for("development_ic")
    shell = PortalShell(page)
    shell.go("/")
    shell.open_zone("People")
    page.get_by_role("navigation", name="Section navigation").get_by_text(
        "Work profile", exact=True
    ).click()
    expect(page).to_have_url(re.compile(rf"/people/{re.escape(reader.person.uuid)}/work-profile"))
    expect(
        page.get_by_role(
            "heading",
            name=re.compile(rf"Work profile · {re.escape(reader.person.display_name)}"),
        )
    ).to_be_visible()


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
    PortalShell(page).go("/people/work-profiles")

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
        PortalShell(page).go("/people/work-profiles")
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


_COUNT_RULE = (
    "A count with no data is 0. Where more is better, 0 gives no points. "
    "Where less is better and the source of the metric has no data for the person, "
    "the count is n/a."
)
_NA_RULE = "n/a gives no score. Its share goes to the other metrics of the pillar."
_OLD_RULE = "No value stays, counts as 0, and lowers the score."
_NA_TOOLTIP = (
    "Nothing to measure in this period. This metric gives no score. "
    "Its share goes to the other metrics of the pillar."
)
_CONFIG = v3_path("/v1/scoring/config")
_SCORING = v3_path("/v1/scoring")


def test_the_calculation_states_the_no_value_rules(
    session_for: Callable[[str], PersonaSession],
    browser_page_for: Callable[[str], Page],
) -> None:
    operator = session_for("admin_operator")
    lead = session_for("dev_lead")
    _publish(operator)

    page = browser_page_for("dev_lead")
    _open_profile(page, lead, lead.person.display_name)
    page.get_by_role("button", name="How it was calculated").click()

    expect(page.get_by_text(_COUNT_RULE)).to_be_visible()
    expect(page.get_by_text(_NA_RULE)).to_be_visible()
    expect(page.get_by_text(_OLD_RULE)).to_have_count(0)


def test_the_profile_shows_a_missing_rate_a_zero_and_no_data(
    session_for: Callable[[str], PersonaSession],
    browser_page_for: Callable[[str], Page],
) -> None:
    operator = session_for("admin_operator")
    admin = scoring_admin(operator)
    viewer = session_for("ceo")
    _publish(operator)
    person = _person_with_no_close(viewer)
    ic = admin.role_id("IC")
    manager = admin.role_id("Manager")
    originals = {ic: _formula(operator, ic), manager: _formula(operator, manager)}
    added_manager = False

    try:
        _save(operator, ic, _flow_and_rates(originals[ic]))
        _publish(operator)
        page = browser_page_for("ceo")
        _open_profile(page, viewer, person["name"])
        page.get_by_role("button", name=re.compile(r"Rates")).click()
        page.get_by_role("button", name="n/a", exact=True).click()
        expect(page.locator("p").filter(has_text=_NA_TOOLTIP)).to_be_visible()
        expect(page.get_by_text("(was 50%)").first).to_be_visible()
        expect(page.get_by_role("button", name="n/a · 1 metric")).to_be_visible()
        page.get_by_role("button", name="How it was calculated").click()
        expect(page.get_by_text("0 · no points")).to_be_visible()
        expect(page.get_by_text("Tasks reopened: n/a")).to_be_visible()

        admin.call(
            "add_person_additional_role",
            {"person_id": person["person_id"], "role_id": manager},
        )
        added_manager = True
        _save(operator, ic, _only_reopened(originals[ic]))
        _save(operator, manager, _only_reopened(originals[manager]))
        _publish(operator)

        _open_profile(page, viewer, person["name"])
        expect(page.get_by_text("No data").first).to_be_visible()
        expect(page.get_by_text("Not scored")).to_have_count(0)
        expect(
            page.get_by_role("button", name="Open the Manager role profile. No data")
        ).to_contain_text("Manager · No data")
        PortalShell(page).go(f"/people/work-profiles?role={ic}")
        row = page.get_by_role("row").filter(has_text=person["name"])
        expect(row.get_by_role("cell", name="No data")).to_be_visible()
        expect(row.get_by_role("cell", name="n/a", exact=True)).to_be_visible()
    finally:
        if added_manager:
            admin.drop_additional_role(person["person_id"], manager)
        for role_id, document in originals.items():
            _save(operator, role_id, document)
        _publish(operator)


def _formula(operator: PersonaSession, role_id: str) -> dict[str, Any]:
    current = operator.client.get(_CONFIG, params={"role": role_id})
    assert current.status_code == 200, current.text[:400]
    return current.json()["config"]


def _save(operator: PersonaSession, role_id: str, document: dict[str, Any]) -> None:
    saved = operator.client.put(_CONFIG, params={"role": role_id}, json_body=document)
    assert saved.status_code == 200, saved.text[:400]


def _flow_and_rates(document: dict[str, Any]) -> dict[str, Any]:
    changed = copy.deepcopy(document)
    closed = _labelled(document, "Tasks closed")
    closed["weight"] = 100
    reopened = _labelled(document, "Tasks reopened")
    reopened["weight"] = 100
    flow = copy.deepcopy(changed["pillars"][0])
    flow["name"] = "Flow"
    flow["weight"] = 50
    flow["metrics"] = [closed]
    rates = copy.deepcopy(changed["pillars"][1])
    rates["name"] = "Rates"
    rates["weight"] = 50
    rates["metrics"] = [reopened]
    changed["pillars"] = [flow, rates]
    return changed


def _only_reopened(document: dict[str, Any]) -> dict[str, Any]:
    changed = copy.deepcopy(document)
    reopened = _labelled(document, "Tasks reopened")
    reopened["weight"] = 100
    pillar = copy.deepcopy(changed["pillars"][0])
    pillar["name"] = "Rates"
    pillar["weight"] = 100
    pillar["metrics"] = [reopened]
    changed["pillars"] = [pillar]
    return changed


def _labelled(document: dict[str, Any], label: str) -> dict[str, Any]:
    for pillar in document["pillars"]:
        for metric in pillar["metrics"]:
            if metric["label"] == label:
                return copy.deepcopy(metric)
    raise AssertionError(f"the formula has no metric {label}")


def _person_with_no_close(lead: PersonaSession) -> dict[str, Any]:
    listing = lead.client.get(_SCORING)
    assert listing.status_code == 200, listing.text[:400]
    body = listing.json()
    ic = next(role["id"] for role in body["roles"] if role["name"] == "IC")
    page = lead.client.get(_SCORING, params={"role": ic})
    assert page.status_code == 200, page.text[:400]
    seen: list[str] = []
    for row in page.json()["people"]:
        if not row.get("scored") or (row.get("main_role") or {}).get("name") != "IC":
            continue
        detail = lead.client.get(_SCORING, params={"person": row["person_id"], "role": ic})
        assert detail.status_code == 200, detail.text[:400]
        metrics = _builtin(detail.json()["person"])
        closed = metrics.get("tasks.closed_task", {})
        reopened = metrics.get("tasks.reopen_rate", {})
        seen.append(f"{row['name']} closed={closed.get('raw')} reopened={reopened.get('raw')}")
        if closed.get("raw") == 0 and reopened.get("raw") is None:
            return {"person_id": row["person_id"], "name": row["name"]}
    raise AssertionError("no IC with 0 closed tasks and no reopen rate: " + "; ".join(seen))


def _builtin(person: dict[str, Any]) -> dict[str, dict[str, Any]]:
    found: dict[str, dict[str, Any]] = {}
    for pillar in person["pillars"]:
        for metric in pillar["metrics"]:
            source = metric.get("source") or {}
            if source.get("kind") == "builtin":
                found[source["metric_key"]] = metric
    return found


def _open_profile(page: Page, lead: PersonaSession, name: str) -> None:
    PortalShell(page).go("/people/work-profiles")
    heading = page.get_by_role("heading", name=re.compile(rf"Work profile · {re.escape(name)}"))
    ready = heading.or_(page.get_by_role("button", name=name))
    expect(ready.first).to_be_visible()
    if heading.count() == 0:
        page.get_by_role("button", name=name).click()
    expect(heading).to_be_visible()
