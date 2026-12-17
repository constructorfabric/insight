"""Each tenant reads its own persons and numbers, although the other tenant shares every ID.

    POST /v1/profiles            a shared email resolves to the caller's own tenant
    POST /v1/visible-persons     the other tenant's persons are never visible
    POST /v1/metric-results      403 for the other tenant's person · own totals exact
    POST /v1/metric-drilldown    403 for the other tenant's person

Tenant A is the stand tenant: its callers are `ceo` and the demo leads. Tenant B
holds `other_tenant_reader`, the lead above every twin. A twin carries the email
and the connector sources of an A person, so a join on email or on source ID
that drops the tenant shows here as a wrong person or a wrong number.

The exact numbers are the seed's own arithmetic for each tenant:
`golden_metrics` for A (asserted in `analytics/test_golden_metrics.py`) and
`tenants.twin_golden_metrics` for B (asserted here).
"""

from __future__ import annotations

from collections.abc import Callable
from datetime import date, timedelta

import pytest
from insight_stand import (
    GoldenTasks,
    Manifest,
    PersonaSession,
    analytics_path,
    identity_path,
)
from insight_stand.api import JsonValue

from ..analytics import MAX_QUERY_SPAN_DAYS, query_window
from ..schemas import MetricResultsResponse, PeriodView, ProblemDocument, Profile, VisiblePersons
from ..v3.personal_lines import ROWS, PersonalLines, read_page, writes_rows

PROFILES = identity_path("/v1/profiles")
VISIBLE_PERSONS = identity_path("/v1/visible-persons")
METRIC_RESULTS = analytics_path("/v1/metric-results")
DRILLDOWN = analytics_path("/v1/metric-drilldown")

READER = "other_tenant_reader"
#: Twinned fixtures. A lead and an IC, as the golden test of tenant A uses.
SHARED = ("dev_lead", "development_ic")
GOLDEN_TASK_METRICS = {
    "tasks.closed": "tasks_closed",
    "tasks.bugs_fixed": "bugs_fixed",
    "tasks.closed_task": "closed_task",
}

pytestmark = [pytest.mark.security, pytest.mark.requires_seed("ceo", READER, *SHARED)]


def _twin(manifest: Manifest, fixture: str) -> str:
    twin = manifest.tenants.twins.get(fixture)
    assert twin is not None, (
        f"the manifest at {manifest.source_path} names no twin of {fixture}: "
        "the stand was seeded without the second tenant's twins"
    )
    return twin


@pytest.fixture(scope="module")
def ceo(session_for: Callable[[str], PersonaSession]) -> PersonaSession:
    return session_for("ceo")


@pytest.fixture(scope="module")
def reader(other_tenant_reader_session: PersonaSession) -> PersonaSession:
    return other_tenant_reader_session


@pytest.mark.parametrize("fixture", SHARED)
def test_a_shared_email_resolves_to_the_callers_own_tenant(
    ceo: PersonaSession, reader: PersonaSession, stand_manifest: Manifest, fixture: str
) -> None:
    original = stand_manifest.fixture(fixture)
    expected = {
        "A": (ceo, original.uuid, stand_manifest.tenant),
        "B": (reader, _twin(stand_manifest, fixture), stand_manifest.tenants.other),
    }

    for label, (session, person_id, tenant) in expected.items():
        response = session.client.post(
            PROFILES, json_body={"value_type": "email", "value": original.email}
        )
        assert response.status_code == 200, (
            f"tenant {label}: {original.email} answered {response.status_code}: "
            f"{response.text[:300]}"
        )
        profile = response.parse(Profile)
        assert (str(profile.person_id), str(profile.insight_tenant_id)) == (person_id, tenant), (
            f"tenant {label}: {original.email} resolved to {profile.person_id} of tenant "
            f"{profile.insight_tenant_id}, not to its own person {person_id}"
        )


def test_no_person_of_one_tenant_is_visible_to_the_other(
    ceo: PersonaSession, reader: PersonaSession, stand_manifest: Manifest
) -> None:
    own_a = [stand_manifest.fixture(name).uuid for name in SHARED]
    own_b = [_twin(stand_manifest, name) for name in SHARED]

    for label, session, own, foreign in (("A", ceo, own_a, own_b), ("B", reader, own_b, own_a)):
        person_ids: list[JsonValue] = [*own, *foreign]
        response = session.client.post(VISIBLE_PERSONS, json_body={"person_ids": person_ids})
        assert response.status_code == 200, (
            f"tenant {label}: status={response.status_code} {response.text[:300]}"
        )
        visible = {str(person_id) for person_id in response.parse(VisiblePersons).visible}
        assert set(own) <= visible, f"tenant {label} cannot see its own persons: {sorted(visible)}"
        assert not visible & set(foreign), (
            f"tenant {label} sees persons of the other tenant: {sorted(visible & set(foreign))}"
        )


def _period(manifest: Manifest) -> dict[str, JsonValue]:
    start, end = query_window(manifest)
    return {"from": start, "to": end}


@pytest.mark.parametrize("fixture", SHARED)
def test_metric_results_refuse_a_person_of_the_other_tenant(
    ceo: PersonaSession, reader: PersonaSession, stand_manifest: Manifest, fixture: str
) -> None:
    asked = (
        ("A asks for B's twin", ceo, _twin(stand_manifest, fixture)),
        ("B asks for A's person", reader, stand_manifest.fixture(fixture).uuid),
    )
    for label, session, person_id in asked:
        response = session.client.post(
            METRIC_RESULTS,
            json_body={
                "entity": {"type": "person", "ids": [person_id]},
                "period": _period(stand_manifest),
                "metrics": [{"metric_key": "tasks.closed", "views": [{"view": "period"}]}],
            },
        )
        assert response.status_code == 403, (
            f"{label} ({person_id}): {response.status_code} {response.text[:300]}"
        )
        assert response.parse(ProblemDocument).status == 403


@pytest.mark.parametrize("fixture", SHARED)
def test_drilldown_refuses_a_person_of_the_other_tenant(
    ceo: PersonaSession, reader: PersonaSession, stand_manifest: Manifest, fixture: str
) -> None:
    asked = (
        ("A asks for B's twin", ceo, _twin(stand_manifest, fixture)),
        ("B asks for A's person", reader, stand_manifest.fixture(fixture).uuid),
    )
    for label, session, person_id in asked:
        response = session.client.post(
            DRILLDOWN,
            json_body={
                "metric_key": "git.commits",
                "entity": {"type": "person", "id": person_id},
                "period": _period(stand_manifest),
                "filters": [],
                "display_dimensions": [],
                "limit": 1,
            },
        )
        assert response.status_code == 403, (
            f"{label} ({person_id}): {response.status_code} {response.text[:300]}"
        )
        assert response.parse(ProblemDocument).status == 403


def _twin_golden(manifest: Manifest) -> GoldenTasks:
    golden = manifest.tenants.twin_golden_metrics
    if golden is None:
        pytest.skip(f"the manifest at {manifest.source_path} carries no twin_golden_metrics")
    if golden.tasks is None:
        pytest.skip(f"twin_golden_metrics version {golden.version} is newer than this suite")
    if "silver" not in manifest.seeded:
        pytest.skip("the stand was seeded without the silver step")
    return golden.tasks


def _slices(window: str) -> list[tuple[str, str]]:
    start_text, _, end_text = window.partition("..")
    start = date.fromisoformat(start_text)
    end = date.fromisoformat(end_text)
    slices: list[tuple[str, str]] = []
    while start <= end:
        slice_end = min(start + timedelta(days=MAX_QUERY_SPAN_DAYS), end)
        slices.append((start.isoformat(), slice_end.isoformat()))
        start = slice_end + timedelta(days=1)
    return slices


def _task_totals(session: PersonaSession, person_id: str, window: str) -> dict[str, float]:
    totals: dict[str, float] = dict.fromkeys(GOLDEN_TASK_METRICS, 0)
    for start, end in _slices(window):
        response = session.client.post(
            METRIC_RESULTS,
            json_body={
                "entity": {"type": "person", "ids": [person_id]},
                "period": {"from": start, "to": end},
                "metrics": [
                    {"metric_key": key, "views": [{"view": "period"}]}
                    for key in GOLDEN_TASK_METRICS
                ],
            },
        )
        assert response.status_code == 200, (
            f"{start}..{end}: status={response.status_code} {response.text[:300]}"
        )
        for metric in response.parse(MetricResultsResponse).metrics:
            for view in metric.root.views:
                assert isinstance(view.root, PeriodView), type(view.root).__name__
                for value in view.root.values:
                    assert value.entity_id == person_id
                    totals[metric.root.metric_key] += value.value or 0
    return totals


@pytest.mark.parametrize("fixture", SHARED)
def test_a_twins_task_totals_are_its_own_tenants_arithmetic(
    reader: PersonaSession, stand_manifest: Manifest, fixture: str
) -> None:
    """Tenant B's numbers, exact. A's issues under the same email and source would add to them."""
    tasks = _twin_golden(stand_manifest)
    original = stand_manifest.fixture(fixture)
    expected = tasks.per_person.get(original.email)
    assert expected is not None, f"twin_golden_metrics has no entry for {original.email}"

    golden_a = stand_manifest.golden_metrics
    own_a = None if golden_a is None or golden_a.tasks is None else golden_a.tasks
    if own_a is not None:
        assert own_a.per_person.get(original.email) != expected, (
            f"the two tenants have the same task totals for {original.email}: "
            "a leak between them would not change the sum"
        )

    got = _task_totals(reader, _twin(stand_manifest, fixture), tasks.window)

    for metric_key, field in GOLDEN_TASK_METRICS.items():
        assert got[metric_key] == getattr(expected, field), (
            f"{metric_key} for the twin of {fixture} ({original.email}) over {tasks.window}: "
            f"the stand answered {got[metric_key]}, its own tenant's seed says "
            f"{getattr(expected, field)}"
        )


@writes_rows
@pytest.mark.requires_v3_core
@pytest.mark.requires_seed("admin_operator")
@pytest.mark.xfail(strict=True, reason="tenant leak #4485")
def test_dataset_rows_of_a_shared_email_go_to_the_callers_own_person(
    lead_session: PersonaSession,
    personal_lines: PersonalLines,
    stand_manifest: Manifest,
) -> None:
    """v3 maps the author email to a person. The other tenant's twin carries the same email."""
    assert stand_manifest.fixture("dev_lead").uuid == personal_lines.person_id

    first = read_page(lead_session, personal_lines)
    rows = list(first["rows"])
    if first["next_cursor"]:
        rows += read_page(lead_session, personal_lines, first["next_cursor"])["rows"]

    assert len(rows) == ROWS, (
        f"the caller's own {ROWS} rows under {lead_session.email} came back as {len(rows)}: "
        "the email resolved to a person of another tenant"
    )
