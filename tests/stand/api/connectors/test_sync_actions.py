from __future__ import annotations

import pytest
from insight_stand import PersonaSession, connectors_path

from ..operations import SOME_CONNECTOR, SOME_SOURCE_ID
from ..schemas import ProblemDocument

START = connectors_path(f"/v1/connectors/{SOME_CONNECTOR}/{SOME_SOURCE_ID}/syncs")
UNKNOWN = connectors_path("/v1/connectors/stand-unknown-connector/main/syncs")
REQUEST_ID = "00000000-0000-4000-8000-000000000001"
CANCEL = f"/{REQUEST_ID}/cancel"
CANCEL_BODY = {"execution_started_at": "2026-01-15T12:00:00Z"}


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
def test_start_requires_an_idempotency_key(admin_operator_session: PersonaSession) -> None:
    response = admin_operator_session.client.request("POST", START)
    assert response.status_code == 400, response.text
    assert response.parse(ProblemDocument).status == 400


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
def test_cancellation_requires_a_run_uuid(admin_operator_session: PersonaSession) -> None:
    response = admin_operator_session.client.request(
        "POST",
        f"{START}/not-a-run-id/cancel",
        json_body=CANCEL_BODY,
    )
    assert response.status_code == 400, response.text
    assert response.parse(ProblemDocument).status == 400


@pytest.mark.security
@pytest.mark.parametrize(
    ("suffix", "body"), [("", None), (CANCEL, CANCEL_BODY)], ids=["start", "cancel"]
)
def test_non_admin_cannot_manage_syncs(
    lead_session: PersonaSession, suffix: str, body: dict[str, str] | None
) -> None:
    response = lead_session.client.request(
        "POST", f"{START}{suffix}", headers={"Idempotency-Key": REQUEST_ID}, json_body=body
    )
    assert response.status_code == 403, response.text
    assert response.parse(ProblemDocument).status == 403


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.requires_ingestion
@pytest.mark.security
@pytest.mark.parametrize(
    ("suffix", "body"), [("", None), (CANCEL, CANCEL_BODY)], ids=["start", "cancel"]
)
def test_unknown_instance_cannot_be_managed(
    admin_operator_session: PersonaSession, suffix: str, body: dict[str, str] | None
) -> None:
    response = admin_operator_session.client.request(
        "POST", f"{UNKNOWN}{suffix}", headers={"Idempotency-Key": REQUEST_ID}, json_body=body
    )
    assert response.status_code == 404, response.text
    assert response.parse(ProblemDocument).status == 404
