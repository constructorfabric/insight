import json
import sys
from pathlib import Path
from typing import Any

import pytest

from insight_seed import config
from insight_seed.keycloak_realm import (
    build_local_login_users,
    build_realm,
    build_values_overlay,
    main,
)
from insight_seed.profiles import OTHER_TENANT_PERSON_UUID


@pytest.fixture
def realm() -> dict[str, Any]:
    return build_realm("user@example.com", "example-tenant", [], "example-secret", 0)


def test_every_user_carries_the_roster_id_as_an_attribute(realm: dict[str, Any]) -> None:
    for user in realm["users"]:
        assert user["attributes"]["idp_sub"] == [user["id"]], user["username"]


@pytest.mark.parametrize("client_id", ["insight", "insight-authenticator"])
def test_both_clients_emit_the_roster_id_claim(realm: dict[str, Any], client_id: str) -> None:
    client = next(client for client in realm["clients"] if client["clientId"] == client_id)
    mapper = next(mapper for mapper in client["protocolMappers"] if mapper["name"] == "idp_sub")

    assert mapper["protocol"] == "openid-connect", client_id
    assert mapper["protocolMapper"] == "oidc-usermodel-attribute-mapper", client_id
    assert mapper["config"] == {
        "user.attribute": "idp_sub",
        "claim.name": "idp_sub",
        "jsonType.label": "String",
        "id.token.claim": "true",
        "access.token.claim": "true",
        "userinfo.token.claim": "true",
    }, client_id


def test_user_profile_preserves_attributes_for_admin_editing(realm: dict[str, Any]) -> None:
    components = realm["components"]["org.keycloak.userprofile.UserProfileProvider"]
    component = next(
        component
        for component in components
        if component["providerId"] == "declarative-user-profile"
    )
    profile = json.loads(component["config"]["kc.user.profile.config"][0])

    assert component["subComponents"] == {}
    assert {attribute["name"] for attribute in profile["attributes"]} == {
        "username",
        "email",
        "firstName",
        "lastName",
    }
    assert profile["unmanagedAttributePolicy"] == "ADMIN_EDIT"


_TENANT = "00000000-df51-5b42-9538-d2b56b7ee953"


def _main_tenant_users(realm: dict[str, Any]) -> list[dict[str, Any]]:
    return [user for user in realm["users"] if user["attributes"]["tenant_id"] == [_TENANT]]


@pytest.mark.parametrize("headcount", [0, config.CANONICAL_ROSTER_SIZE + 3])
def test_values_overlay_holds_the_main_tenant_roster_of_the_realm(headcount: int) -> None:
    realm = build_realm("user@example.com", _TENANT, [], "example-secret", headcount)
    overlay = build_values_overlay(
        "insight", build_local_login_users("user@example.com", headcount)
    )

    expected = [
        {
            "id": user["id"],
            "email": user["email"],
            "firstName": user["firstName"],
            "lastName": user["lastName"],
            "orgUnit": user["attributes"]["org_unit"][0],
        }
        for user in _main_tenant_users(realm)
    ]
    assert overlay == {"localLoginUsers": {"insight": expected}}, f"headcount={headcount}"


def test_values_overlay_leaves_out_the_second_tenant() -> None:
    users = build_local_login_users("user@example.com", 0)

    assert OTHER_TENANT_PERSON_UUID not in {user.id for user in users}


def test_values_overlay_carries_no_credential() -> None:
    overlay = build_values_overlay("insight", build_local_login_users("user@example.com", 0))
    keys = {key for user in overlay["localLoginUsers"]["insight"] for key in user}

    assert keys == {"id", "email", "firstName", "lastName", "orgUnit"}


@pytest.mark.parametrize("realm_name", ["insight", "acme"])
def test_values_out_writes_an_overlay_without_a_tenant(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, realm_name: str
) -> None:
    monkeypatch.delenv(config.TENANT_ENV, raising=False)
    monkeypatch.delenv(config.ORG_HEADCOUNT_ENV, raising=False)
    out = tmp_path / "overlay.yaml"
    monkeypatch.setattr(
        sys,
        "argv",
        [
            "insight-seed-realm",
            "--dev-email",
            "user@example.com",
            "--realm",
            realm_name,
            "--values-out",
            str(out),
        ],
    )

    main()

    written = json.loads(out.read_text())
    assert list(written["localLoginUsers"]) == [realm_name], realm_name
    assert len(written["localLoginUsers"][realm_name]) == config.CANONICAL_ROSTER_SIZE


def test_cli_refuses_a_run_with_no_output(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(sys, "argv", ["insight-seed-realm", "--dev-email", "user@example.com"])

    with pytest.raises(SystemExit):
        main()
