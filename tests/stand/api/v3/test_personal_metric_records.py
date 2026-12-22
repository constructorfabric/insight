from __future__ import annotations

from datetime import datetime, timedelta

import pytest
from insight_stand import Manifest, PersonaSession

from .personal_lines import (
    NOTE,
    PAGE_ROWS,
    ROWS,
    PersonalLines,
    read_page,
    records_path,
    slow_client,
    writes_rows,
)

pytestmark = [
    pytest.mark.requires_v3_core,
    pytest.mark.requires_seed("admin_operator", "dev_lead"),
]

# Only the compose stand publishes ClickHouse to the runner. A test that needs
# written rows carries this mark; a test that needs none runs on every stand.


@pytest.mark.reliability
def test_a_period_with_no_record_answers_an_empty_page(
    lead_session: PersonaSession,
    personal_metric: PersonalLines,
) -> None:
    # The period ends a week before the day the other tests write, so it holds
    # no record on any stand and in any test order.
    written = datetime.fromisoformat(personal_metric.day).date()
    quiet = {
        "person_id": personal_metric.person_id,
        "from": (written - timedelta(days=8)).isoformat(),
        "to": (written - timedelta(days=7)).isoformat(),
    }

    response = slow_client(lead_session).post(
        records_path(personal_metric.metric_id), json_body=quiet
    )

    assert response.status_code == 200, f"status={response.status_code} {response.text[:400]}"
    page = response.json()
    assert set(page) == {"columns", "value", "rows", "next_cursor"}, page.keys()
    assert [column["key"] for column in page["columns"]] == ["time", "author", "lines", "title"]
    assert page["rows"] == [], page["rows"][:3]
    assert page["next_cursor"] is None


@writes_rows
@pytest.mark.reliability
@pytest.mark.xfail(strict=True, reason="tenant leak #4485")
def test_the_records_of_a_personal_metric_page_by_cursor_to_the_last_record(
    lead_session: PersonaSession,
    personal_lines: PersonalLines,
) -> None:
    first = read_page(lead_session, personal_lines)

    assert set(first) == {"columns", "value", "rows", "next_cursor"}, first.keys()
    assert [column["key"] for column in first["columns"]] == ["time", "author", "lines", "title"]
    assert first["value"] == "lines"
    assert len(first["rows"]) == PAGE_ROWS, len(first["rows"])
    assert first["next_cursor"], first["next_cursor"]

    second = read_page(lead_session, personal_lines, first["next_cursor"])

    assert len(second["rows"]) == ROWS - PAGE_ROWS, len(second["rows"])
    assert second["next_cursor"] is None
    rows = first["rows"] + second["rows"]
    times = [row["values"]["time"] for row in rows]
    assert times == sorted(times, reverse=True), times[:5]
    titles = {row["values"]["title"] for row in rows}
    assert titles == {f"{NOTE} {index}" for index in range(ROWS)}


@writes_rows
@pytest.mark.reliability
@pytest.mark.xfail(strict=True, reason="tenant leak #4485")
def test_the_records_refuse_a_cursor_they_did_not_issue(
    lead_session: PersonaSession,
    personal_lines: PersonalLines,
) -> None:
    path = records_path(personal_lines.metric_id)
    client = slow_client(lead_session)

    broken = client.post(path, json_body=personal_lines.asked("not-a-cursor"))
    assert broken.status_code == 400, f"status={broken.status_code} {broken.text[:400]}"

    issued = read_page(lead_session, personal_lines)["next_cursor"]
    assert issued
    day_before = (datetime.fromisoformat(personal_lines.day) - timedelta(days=1)).date()
    other_window = {**personal_lines.asked(issued), "from": day_before.isoformat()}
    moved = client.post(path, json_body=other_window)
    assert moved.status_code == 400, f"status={moved.status_code} {moved.text[:400]}"


@writes_rows
@pytest.mark.requires_seed("other_tenant_lead")
@pytest.mark.security
def test_another_tenant_reads_no_record_of_this_tenant(
    lead_session: PersonaSession,
    other_tenant_session: PersonaSession,
    personal_lines: PersonalLines,
    stand_manifest: Manifest,
) -> None:
    assert stand_manifest.fixture("other_tenant_lead").uuid != personal_lines.person_id
    read_page(lead_session, personal_lines)

    hidden = other_tenant_session.client.post(
        records_path(personal_lines.metric_id),
        json_body=personal_lines.asked(),
    )

    assert hidden.status_code == 404, f"status={hidden.status_code} {hidden.text[:400]}"
    assert f"metric `{personal_lines.metric_id}` was not found" in hidden.text, hidden.text[:400]
    assert "rows" not in hidden.json(), hidden.text[:400]
