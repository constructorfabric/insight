"""`/v1/connectors` on connectors — an owner adds, changes and removes connector instances.

    GET    /v1/connectors                          200 on an install with a Secret store · 503 without one · 403
    POST   /v1/connectors                          400 per-field problems · 415 wrong-ct · 403
    GET    /v1/connectors/{connector}/{source_id}  400 unparsable path · 404 unknown instance · 403
    PATCH  /v1/connectors/{connector}/{source_id}  428 no If-Match · 400 weak If-Match · 415 not a merge patch · 404 unknown instance · 403
    DELETE /v1/connectors/{connector}/{source_id}  428 no If-Match · 400 weak If-Match · 404 unknown instance · 403

Each write puts the credentials of a tenant into a Kubernetes Secret, so the
role gates and the tenant boundary are the whole of the security. A
regression that dropped the gate would let any signed-in caller replace the
credentials of a connector.

The suite never adds an instance. A real instance makes reconcile create an
Airbyte source and a sync on the stand, and the next run would see them. The
cases here are the refusals that the service gives before its first write. The
service checks the form, the media type and If-Match before it reads the store,
so these cases hold on compose too, where the service has no cluster. Only the
404 case needs a stand with ingestion. The two-tenant cases and the writes are
in the unit tests of the service (`src/api/connector_instances/tests.rs`).

The 401 half is in `test_gateway.py`, swept over every operation at once.
"""

from __future__ import annotations

import pytest
from insight_stand import (
    ApiClient,
    ApiResponse,
    JsonValue,
    Manifest,
    PersonaSession,
    connectors_path,
)

from ..operations import SOME_CONNECTOR, SOME_SOURCE_ID
from ..schemas import ConnectorCatalog, ProblemDocument
from ..schemas.connectors import InstanceList, ManagedBy

INSTANCES = connectors_path("/v1/connectors")
CATALOG = connectors_path("/v1/connector-catalog")
UNKNOWN = connectors_path(f"/v1/connectors/{SOME_CONNECTOR}/{SOME_SOURCE_ID}")
MERGE_PATCH = "application/merge-patch+json"
ROUTES: list[tuple[str, str, JsonValue]] = [
    ("GET", INSTANCES, None),
    ("POST", INSTANCES, {"connector": "github", "display_name": "Example"}),
    ("GET", UNKNOWN, None),
    ("PATCH", UNKNOWN, {"display_name": "Example"}),
    ("DELETE", UNKNOWN, None),
]


def _violations(response: ApiResponse) -> list[str]:
    violations = response.parse(ProblemDocument).context.get("field_violations")
    assert isinstance(violations, list), f"no field_violations: {response.text[:300]}"
    return [str(violation["field"]) for violation in violations if isinstance(violation, dict)]


@pytest.mark.security
def test_an_unauthenticated_caller_never_reaches_any_of_this(api_client: ApiClient) -> None:
    """Proven per operation by `test_gateway.py`, spot-checked here so this
    module carries its own reason for using a session at all."""
    assert api_client.get(INSTANCES).status_code == 401


@pytest.mark.security
@pytest.mark.parametrize(("method", "path", "body"), ROUTES, ids=[f"{m} {p}" for m, p, _ in ROUTES])
def test_a_caller_without_the_admin_grant_reaches_no_instance(
    api: ApiClient, method: str, path: str, body: JsonValue
) -> None:
    """Only an admin reads or writes the credentials of a connector."""
    response = api.request(method, path, headers={"If-Match": '"1"'}, json_body=body)
    assert response.status_code == 403, (
        f"{method} {path} answered {response.status_code} to a caller holding no admin "
        f"grant: {response.text[:300]}"
    )
    assert response.parse(ProblemDocument).status == 403


@pytest.mark.requires_seed("admin_operator", "dev_lead")
@pytest.mark.security
def test_an_admin_who_is_not_an_owner_writes_no_instance(
    plain_admin_session: PersonaSession, stand_manifest: Manifest
) -> None:
    """The refusal comes before the checks of the form and of If-Match."""
    client = plain_admin_session.client
    stored = stand_manifest.capabilities.connector_secrets
    for path, expected in ((INSTANCES, 200 if stored else 503), (UNKNOWN, 404 if stored else 503)):
        read = client.get(path)
        assert read.status_code == expected, f"{path}: {read.status_code} {read.text[:300]}"

    for method, path, body in ROUTES:
        if method == "GET":
            continue
        response = client.request(method, path, json_body=body)
        assert response.status_code == 403, (
            f"{method}: {response.status_code} {response.text[:300]}"
        )
        problem = response.parse(ProblemDocument)
        assert problem.context["reason"] == "owner_role_required", method
        assert problem.detail == "Only an owner can add, change or remove a connector.", method


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
def test_an_admin_lists_the_instances_where_the_install_stores_them(
    admin_operator_session: PersonaSession, stand_manifest: Manifest
) -> None:
    """An install without a Kubernetes cluster has no Secret store.

    There the list answers 503 and says why, instead of an empty list that
    would tell the admin that the tenant has no connector. Where the store
    exists, an operator instance, or an instance of a connector that the
    catalog does not mark `ui_supported`, is read-only and carries no
    revision, so the portal cannot send a change for it. No row serves a
    secret value.
    """
    response = admin_operator_session.client.get(INSTANCES)
    if not stand_manifest.capabilities.connector_secrets:
        assert response.status_code == 503, f"status={response.status_code} {response.text[:300]}"
        assert "not available" in response.parse(ProblemDocument).detail
        return

    assert response.status_code == 200, f"status={response.status_code} {response.text[:300]}"
    catalog = admin_operator_session.client.get(CATALOG).parse(ConnectorCatalog)
    configurable = {entry.name for entry in catalog.connectors if entry.ui_supported}
    for row in response.parse(InstanceList).instances:
        read_only = row.managed_by == ManagedBy.operator or row.connector not in configurable
        assert row.read_only == read_only, row
        assert (row.revision is None) == read_only, row
        assert set(row.secret_fields).isdisjoint(row.fields), row


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
def test_a_form_with_problems_names_each_field_and_is_not_saved(
    admin_operator_session: PersonaSession,
) -> None:
    """Each problem names the catalog key, so the portal marks the field.

    A key that the catalog does not list is refused, so a form cannot set the
    tenant or the source id that reconcile adds to the Airbyte config.
    """
    response = admin_operator_session.client.post(
        INSTANCES,
        json_body={
            "connector": "github",
            "display_name": "Example",
            "fields": {
                "github_organizations": "example-org",
                "github_start_date": "15.01.2026",
                "insight_tenant_id": "00000000-0000-4000-8000-000000000001",
            },
        },
    )
    assert response.status_code == 400, f"status={response.status_code} {response.text[:300]}"
    fields = _violations(response)
    assert fields == [
        "github_organizations",
        "github_start_date",
        "github_token",
        "insight_tenant_id",
    ], fields


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.security
def test_a_body_with_a_key_that_the_operation_does_not_have_is_refused(
    admin_operator_session: PersonaSession,
) -> None:
    """The tenant comes from the token only, so a body cannot name one."""
    response = admin_operator_session.client.post(
        INSTANCES,
        json_body={
            "connector": "github",
            "display_name": "Example",
            "tenant": "00000000-0000-4000-8000-000000000001",
        },
    )
    assert response.status_code == 400, f"status={response.status_code} {response.text[:300]}"
    assert _violations(response) == ["body"]


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
@pytest.mark.parametrize(
    ("connector", "why"),
    [
        ("gitlab", "only an operator adds a connector that the portal cannot configure"),
        ("zoom-joined", "a bundled connector comes with its main connector"),
        ("stand-unknown-connector", "the catalog has no such connector"),
    ],
)
def test_a_connector_that_an_owner_cannot_add_is_refused(
    admin_operator_session: PersonaSession, connector: str, why: str
) -> None:
    response = admin_operator_session.client.post(
        INSTANCES, json_body={"connector": connector, "display_name": "Example"}
    )
    assert response.status_code == 400, f"{why}: {response.status_code} {response.text[:300]}"
    assert _violations(response) == ["connector"], why


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
def test_a_form_that_is_not_json_is_refused_on_media_type(
    admin_operator_session: PersonaSession,
) -> None:
    response = admin_operator_session.client.post(
        INSTANCES, content="connector=github", headers={"Content-Type": "text/plain"}
    )
    assert response.status_code == 415, f"status={response.status_code} {response.text[:300]}"
    assert response.parse(ProblemDocument).status == 415


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
def test_a_change_that_is_not_a_merge_patch_is_refused_on_media_type(
    admin_operator_session: PersonaSession,
) -> None:
    response = admin_operator_session.client.request(
        "PATCH",
        UNKNOWN,
        headers={"If-Match": '"1"', "Content-Type": "application/json"},
        content='{"display_name": "Example"}',
    )
    assert response.status_code == 415, f"status={response.status_code} {response.text[:300]}"
    assert response.parse(ProblemDocument).status == 415


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
def test_an_unparsable_instance_path_is_a_bad_request(
    admin_operator_session: PersonaSession,
) -> None:
    response = admin_operator_session.client.get(
        connectors_path(f"/v1/connectors/Not_A_Connector/{SOME_SOURCE_ID}")
    )
    assert response.status_code == 400, f"status={response.status_code} {response.text[:300]}"
    assert response.parse(ProblemDocument).status == 400


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.reliability
@pytest.mark.parametrize("method", ["PATCH", "DELETE"])
@pytest.mark.parametrize(
    ("if_match", "expected"),
    [(None, 428), ('W/"1"', 400), ("1", 400)],
    ids=["missing", "weak", "unquoted"],
)
def test_a_change_or_a_delete_needs_one_strong_etag(
    admin_operator_session: PersonaSession, method: str, if_match: str | None, expected: int
) -> None:
    """Without the ETag of what the owner read, a write could undo the change
    of another owner, so it is refused before the service reads the instance."""
    headers = {"Content-Type": MERGE_PATCH} if method == "PATCH" else {}
    if if_match is not None:
        headers["If-Match"] = if_match
    response = admin_operator_session.client.request(
        method,
        UNKNOWN,
        headers=headers,
        content='{"display_name": "Example"}' if method == "PATCH" else None,
    )
    assert response.status_code == expected, f"status={response.status_code} {response.text[:300]}"
    assert response.parse(ProblemDocument).status == expected


@pytest.mark.requires_seed("admin_operator")
@pytest.mark.requires_ingestion
@pytest.mark.security
@pytest.mark.parametrize("method", ["GET", "PATCH", "DELETE"])
def test_an_instance_that_the_tenant_does_not_have_is_not_found(
    admin_operator_session: PersonaSession, method: str
) -> None:
    """The same 404 serves an instance of another tenant, so the answer does
    not tell an admin which instances other tenants have."""
    headers = {"If-Match": '"1"'}
    if method == "PATCH":
        headers["Content-Type"] = MERGE_PATCH
    response = admin_operator_session.client.request(
        method,
        UNKNOWN,
        headers=headers,
        json_body={"display_name": "Example"} if method == "PATCH" else None,
    )
    assert response.status_code == 404, f"status={response.status_code} {response.text[:300]}"
    assert response.parse(ProblemDocument).status == 404
