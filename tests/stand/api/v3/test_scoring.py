from __future__ import annotations

import copy
from collections.abc import Callable
from datetime import date, timedelta

import pytest
from insight_stand import ApiClient, PersonaSession, analytics_path, v3_path

from .scoring_admin import mcp_consent, scoring_admin

pytestmark = [
    pytest.mark.requires_v3_core,
    pytest.mark.requires_seed("admin_operator", "dev_lead"),
]

SCORING = v3_path("/v1/scoring")
CONFIG = v3_path("/v1/scoring/config")
RUNS = v3_path("/v1/scoring/runs")
METRIC_RESULTS = analytics_path("/v1/metric-results")
STALE = "tasks.stale_in_progress"


def _slow(session: PersonaSession) -> ApiClient:
    return ApiClient(
        base_url=session.client.base_url,
        session=session.client.session,
        timeout_s=180.0,
    )


def _scored_person(body: dict) -> dict:
    scored = [
        person
        for person in body["people"]
        if person.get("scored") and (person.get("main_role") or {}).get("name") == "IC"
    ]
    assert scored, body["people"]
    return scored[0]


def _publish(admin: PersonaSession) -> None:
    response = _slow(admin).post(RUNS, json_body={})
    assert response.status_code == 200, f"status={response.status_code} {response.text[:400]}"


def _ic_page(session: PersonaSession) -> dict:
    listing = session.client.get(SCORING)
    assert listing.status_code == 200, f"status={listing.status_code} {listing.text[:400]}"
    ic = next(role["id"] for role in listing.json()["roles"] if role["name"] == "IC")

    role_page = session.client.get(SCORING, params={"role": ic})
    assert role_page.status_code == 200, f"status={role_page.status_code} {role_page.text[:400]}"
    return role_page.json()


def _scores(page: dict) -> dict[str, int]:
    return {row["person_id"]: row["score"] for row in page["people"] if row["scored"]}


@pytest.mark.security
def test_a_member_cannot_publish_a_run_or_save_a_formula(lead_session: PersonaSession) -> None:
    refused = lead_session.client.post(RUNS, json_body={})
    assert refused.status_code == 403, f"status={refused.status_code} {refused.text[:300]}"
    current = lead_session.client.get(CONFIG)
    assert current.status_code == 200, f"status={current.status_code} {current.text[:300]}"
    saved = lead_session.client.put(CONFIG, json_body=current.json()["config"])
    assert saved.status_code == 403, f"status={saved.status_code} {saved.text[:300]}"


@pytest.mark.reliability
def test_an_administrator_saves_the_current_formula(admin_operator_session: PersonaSession) -> None:
    current = admin_operator_session.client.get(CONFIG)
    assert current.status_code == 200, f"status={current.status_code} {current.text[:300]}"
    saved = admin_operator_session.client.put(CONFIG, json_body=current.json()["config"])
    assert saved.status_code == 200, f"status={saved.status_code} {saved.text[:300]}"
    assert "version" in saved.json()


@pytest.mark.reliability
def test_an_administrator_recalculates_over_mcp_and_the_list_reads_that_run(
    admin_operator_session: PersonaSession,
    lead_session: PersonaSession,
) -> None:
    admin = scoring_admin(admin_operator_session)

    published = admin.call("recalculate_scores")

    assert published["run_id"], published
    listing = lead_session.client.get(SCORING)
    assert listing.status_code == 200, f"status={listing.status_code} {listing.text[:400]}"
    body = listing.json()
    assert body["run_id"] == published["run_id"], body
    assert (body["from"], body["to"]) == (published["from"], published["to"]), body


@pytest.mark.security
def test_a_member_cannot_recalculate_over_mcp(member_session: PersonaSession) -> None:
    consent = mcp_consent(member_session)

    assert consent.status_code == 302, f"status={consent.status_code} {consent.text[:300]}"
    assert "error=access_denied" in consent.headers["location"], consent.headers["location"]


@pytest.mark.reliability
def test_the_next_score_uses_a_saved_formula_change(
    admin_operator_session: PersonaSession,
    lead_session: PersonaSession,
) -> None:
    operator = _slow(admin_operator_session)
    current = operator.get(CONFIG)
    assert current.status_code == 200, f"status={current.status_code} {current.text[:300]}"
    original = current.json()["config"]
    changed = copy.deepcopy(original)
    weights = (80, 10, 10)
    for pillar, weight in zip(changed["pillars"], weights, strict=True):
        pillar["weight"] = weight

    _publish(admin_operator_session)
    before = _ic_page(lead_session)
    try:
        saved = operator.put(CONFIG, json_body=changed)
        assert saved.status_code == 200, f"status={saved.status_code} {saved.text[:300]}"
        _publish(admin_operator_session)
        after = _ic_page(lead_session)
    finally:
        restored = operator.put(CONFIG, json_body=original)
        assert restored.status_code == 200, f"status={restored.status_code} {restored.text[:300]}"
        _publish(admin_operator_session)

    heads = {pillar["id"]: pillar["weight"] for pillar in after["pillars"]}
    assert tuple(heads.values()) == weights, after["pillars"]

    scored = [row for row in after["people"] if row["scored"]]
    assert scored, after["people"]
    role_id = after["role"]["id"]
    for row in scored:
        person = _person(lead_session, row["person_id"], role_id)
        expected = (
            sum(
                pillar["level"] * pillar["share"]
                for pillar in person["pillars"]
                if pillar["applicable"] and pillar["share"] is not None
            )
            / 100
        )
        assert abs(person["score"] - expected) <= 1, person

    assert _scores(after).keys() == _scores(before).keys()
    assert _scores(after) != _scores(before), _scores(after)


@pytest.mark.reliability
def test_a_run_refuses_a_window(admin_operator_session: PersonaSession) -> None:
    response = admin_operator_session.client.post(
        RUNS,
        json_body={"from": "2026-06-06", "to": "2026-07-06"},
    )
    assert response.status_code == 400, f"status={response.status_code} {response.text[:300]}"


@pytest.mark.reliability
def test_a_published_run_lists_roles_and_a_main_role(
    admin_operator_session: PersonaSession,
    lead_session: PersonaSession,
) -> None:
    _publish(admin_operator_session)

    config = lead_session.client.get(CONFIG)
    assert config.status_code == 200, f"status={config.status_code} {config.text[:300]}"
    assert "config" in config.json()

    listing = lead_session.client.get(SCORING)
    assert listing.status_code == 200, f"status={listing.status_code} {listing.text[:400]}"
    body = listing.json()
    names = [role["name"] for role in body["roles"]]
    assert "IC" in names, body["roles"]
    assert "Manager" in names, body["roles"]
    assert body["pillars"] == []
    assert body["people"], "the published run has nobody the caller can see"

    person = _scored_person(body)
    detail = lead_session.client.get(SCORING, params={"person": person["person_id"]})
    assert detail.status_code == 200, f"status={detail.status_code} {detail.text[:400]}"
    viewed = detail.json()
    assert viewed["main_role"]["name"] == "IC"


def _person(session: PersonaSession, person_id: str, role_id: str) -> dict:
    detail = session.client.get(SCORING, params={"person": person_id, "role": role_id})
    assert detail.status_code == 200, f"status={detail.status_code} {detail.text[:400]}"
    return detail.json()["person"]


def _metrics(person: dict) -> list[dict]:
    return [metric for pillar in person["pillars"] for metric in pillar["metrics"]]


def _metric_key(metric: dict) -> str | None:
    source = metric.get("source") or {}
    if source.get("kind") == "builtin":
        return source.get("metric_key")
    return None


@pytest.mark.reliability
def test_a_zero_metric_keeps_a_number_and_a_zero_gives_no_percentile(
    admin_operator_session: PersonaSession,
    lead_session: PersonaSession,
) -> None:
    _publish(admin_operator_session)
    page = _ic_page(lead_session)
    role_id = page["role"]["id"]
    scored = [row for row in page["people"] if row["scored"]]
    assert scored, page["people"]
    saw_zero_rule = False
    saw_zero_raw = False
    for row in scored:
        person = _person(lead_session, row["person_id"], role_id)
        for metric in _metrics(person):
            if metric["no_value"] != "zero":
                continue
            saw_zero_rule = True
            if not metric["applicable"]:
                assert metric["better"] == "less", metric
                assert metric["raw"] is None, metric
                continue
            assert isinstance(metric["raw"], (int, float)), metric
            if metric["raw"] == 0 and metric["better"] == "more":
                saw_zero_raw = True
                assert metric["percentile"] == 0, metric
    assert saw_zero_rule, "the default formula has no zero metric"
    assert saw_zero_raw, "no scored person has a zero on a more-is-better metric"


@pytest.mark.reliability
def test_scoring_shares_sum_to_the_pillar_and_the_score(
    admin_operator_session: PersonaSession,
    lead_session: PersonaSession,
) -> None:
    _publish(admin_operator_session)
    page = _ic_page(lead_session)
    role_id = page["role"]["id"]
    scored = [row for row in page["people"] if row["scored"] and not row["no_data"]]
    assert scored, page["people"]
    for row in scored:
        person = _person(lead_session, row["person_id"], role_id)
        expected = 0.0
        for pillar in person["pillars"]:
            scoring = [metric for metric in pillar["metrics"] if metric["applicable"]]
            for metric in pillar["metrics"]:
                if metric["applicable"]:
                    assert metric["share"] is not None, metric
                else:
                    assert metric["share"] is None, metric
            if not pillar["applicable"]:
                assert pillar["share"] is None, pillar
                assert scoring == [], pillar
                continue
            total = sum(metric["share"] for metric in scoring)
            assert abs(total - 100) <= 1, pillar
            assert pillar["share"] is not None, pillar
            expected += pillar["level"] * pillar["share"]
        assert abs(person["score"] - expected / 100) <= 1, person


@pytest.mark.reliability
def test_a_closed_task_with_no_reopen_reads_zero(
    admin_operator_session: PersonaSession,
    lead_session: PersonaSession,
) -> None:
    _publish(admin_operator_session)
    page = _ic_page(lead_session)
    role_id = page["role"]["id"]
    scored = [row for row in page["people"] if row["scored"]]
    assert scored, page["people"]
    saw_zero = False
    for row in scored:
        person = _person(lead_session, row["person_id"], role_id)
        by_key = {_metric_key(metric): metric for metric in _metrics(person)}
        closed = by_key.get("tasks.closed_task")
        reopened = by_key.get("tasks.reopen_rate")
        assert closed is not None and reopened is not None, person["pillars"]
        closed_raw = closed["raw"]
        if isinstance(closed_raw, (int, float)) and closed_raw > 0:
            assert reopened["applicable"] is True, reopened
            assert reopened["raw"] >= 0, reopened
            saw_zero = saw_zero or reopened["raw"] == 0
        else:
            assert reopened["raw"] is None, reopened
            assert reopened["applicable"] is False, reopened
    assert saw_zero, "no scored person closed a task and reopened none"


def _source_presence(
    session: PersonaSession, people: list[str], start: str, end: str
) -> dict[str, bool]:
    response = _slow(session).post(
        METRIC_RESULTS,
        json_body={
            "entity": {"type": "person", "ids": people},
            "period": {"from": start, "to": end},
            "metrics": [{"metric_key": STALE, "views": [{"view": "source_presence"}]}],
        },
    )
    assert response.status_code == 200, f"status={response.status_code} {response.text[:400]}"
    (metric,) = response.json()["metrics"]
    (view,) = metric["views"]
    assert view["view"] == "source_presence", view
    answered = {row["entity_id"]: row["present"] for row in view["values"]}
    assert sorted(answered) == sorted(people), answered
    return answered


@pytest.mark.reliability
@pytest.mark.requires_seed("ceo")
def test_stale_work_is_zero_with_task_rows_and_n_a_without_them(
    admin_operator_session: PersonaSession,
    session_for: Callable[[str], PersonaSession],
) -> None:
    viewer = session_for("ceo")
    _publish(admin_operator_session)
    page = _ic_page(viewer)
    role_id = page["role"]["id"]
    scored = [row for row in page["people"] if row["scored"]]
    assert scored, page["people"]
    last_day = (date.fromisoformat(page["to"]) - timedelta(days=1)).isoformat()
    present = _source_presence(
        viewer,
        [row["person_id"] for row in scored],
        page["from"],
        last_day,
    )

    zeros: list[dict] = []
    with_rows: list[dict] = []
    without_rows: list[dict] = []
    for row in scored:
        person = _person(viewer, row["person_id"], role_id)
        stale = next(metric for metric in _metrics(person) if _metric_key(metric) == STALE)
        if present[row["person_id"]]:
            assert stale["applicable"] is True, stale
            assert stale["share"] is not None, stale
            with_rows.append(stale)
            if stale["raw"] == 0:
                zeros.append(stale)
        else:
            assert stale["raw"] is None, stale
            assert stale["applicable"] is False, stale
            assert stale["share"] is None, stale
            without_rows.append(stale)

    assert zeros, "no scored person has task rows and no stale issue"
    assert without_rows, "every scored person has task rows"
    best = max(stale["percentile"] for stale in with_rows)
    for stale in zeros:
        assert stale["percentile"] == best, (stale, best)
