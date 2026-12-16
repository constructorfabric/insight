"""`GET /v1/connector-catalog` on connectors — the predefined connectors an admin can add.

    GET /v1/connector-catalog   200 for the admin operator · 403 for everybody else

The portal builds its "add a connector" form from this list. The catalog is
embedded in the connectors image, so a deployed-path test proves that the
image the stand runs serves it through the gateway, behind the admin gate.

The list is the same for every tenant, so the refusal is the whole boundary:
a regression that dropped the gate would show every signed-in caller which
fields each connector asks for. The `mock` connector is a development aid and
is offered only when the service config turns it on, which the stand does not.

The 401 half is in `test_gateway.py`, swept over every operation at once.
"""

from __future__ import annotations

import pytest
from insight_stand import ApiClient, PersonaSession, connectors_path

from ..schemas import ConnectorCatalog, ProblemDocument

CATALOG = connectors_path("/v1/connector-catalog")


@pytest.mark.security
def test_an_unauthenticated_caller_never_reaches_any_of_this(
    api_client: ApiClient,
) -> None:
    """Proven per operation by `test_gateway.py`, spot-checked here so this
    module carries its own reason for using a session at all."""
    assert api_client.get(CATALOG).status_code == 401


@pytest.mark.security
def test_the_catalog_is_refused_without_the_admin_grant(api: ApiClient) -> None:
    """Only an admin adds a connector, so only an admin reads the form behind it."""
    response = api.get(CATALOG)
    assert response.status_code == 403, (
        f"the connector catalog answered {response.status_code} to a caller holding no "
        f"admin grant: {response.text[:300]}"
    )
    assert response.parse(ProblemDocument).status == 403


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
def test_an_admin_gets_the_predefined_connectors_without_the_mock(
    admin_operator_session: PersonaSession,
) -> None:
    """`github` stands for the predefined connectors; `mock` must stay out.

    An empty list would leave the portal with nothing to add. A `mock` entry
    would offer a development connector to a tenant admin.
    """
    response = admin_operator_session.client.get(CATALOG)
    assert response.status_code == 200, f"status={response.status_code} {response.text[:300]}"
    names = {entry.name for entry in response.parse(ConnectorCatalog).connectors}
    assert "github" in names, f"the catalog does not offer github: {sorted(names)}"
    assert "mock" not in names, (
        "the catalog offers the mock connector on a stand that did not turn it on"
    )
