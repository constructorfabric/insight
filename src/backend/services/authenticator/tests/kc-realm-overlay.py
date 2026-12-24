#!/usr/bin/env python3
"""Turn the generated compose realm into the e2e rig's Keycloak import set.

Input is `insight-seed-realm` output (the roster realm the compose stack imports).
The rig needs the same realm plus what only the e2e suites care about:

- a short access-token lifespan, so the authenticator's background refresher
  cycles in seconds (`e2e_refresher`) instead of minutes;
- the client's back-channel logout registration, pointing back at the
  authenticator running on the docker host (`e2e_backchannel`);
- dedicated test users, so no two suites (and no two tests inside the
  parallel `e2e_override` suite) share a principal — one test's revoke-all
  or admin disable must never reach a sibling's live session;
- one test user without a `tenant_id` attribute, so its id_token carries no
  tenant claim (`e2e_login_loop`);
- one test user of another tenant (`--other-tenant-id`), so a sign-in on the
  host of the realm tenant returns a token of another tenant (`e2e_hostmap`);
- a second, user-less realm (`--second-realm`) as the second issuer of the
  host-keyed map (`e2e_hostmap`). User-less because Keycloak's user ids are
  globally unique across realms, so importing the roster twice collides;
- a user-less brokered realm (`--brokered-realm`) whose users sign in through
  IdPs that broker an upstream realm (`--upstream-realm`), so each token
  carries the `idp_alias` of its IdP (`e2e_brokered_login`).

Passwords and tenant ids are read off the input realm rather than restated,
so this script cannot drift from the generator.

Usage:
    python3 kc-realm-overlay.py --realm realm-insight.generated.json \
        --out-dir .artifacts/keycloak-import --second-realm insight-b \
        --backchannel-url http://host.docker.internal:8083/auth/oidc/back-channel-logout \
        --access-token-lifespan 15 \
        --brokered-realm insight-brokered --upstream-realm upstream \
        --brokered-redirect http://localhost:8089/auth/callback \
        --kc-base http://localhost:8084 \
        --other-tenant-id 00000000-0000-4000-8000-00000000000b
"""

from __future__ import annotations

import argparse
import copy
import json
from pathlib import Path

TEST_USERS = {
    "backchannel@example.com": "e2e_backchannel::back_channel_logout_kills_the_users_sessions",
    "refresh-victim@example.com": "e2e_refresher::refresher_outage_survives_and_invalid_grant_kills",
    "refresh-survivor@example.com": "e2e_refresher::refresher_outage_survives_and_invalid_grant_kills",
    "viewer-mints@example.com": "e2e_override::override_mints_the_session_for_the_target_person",
    "target-mints@example.com": "e2e_override::override_mints_the_session_for_the_target_person",
    "viewer-relogin@example.com": "e2e_override::override_relogin_swaps_the_target_and_kills_the_old_session",
    "viewer-switch@example.com": "e2e_override::override_switch_without_logout_revokes_the_presented_session",
    "viewer-unknown@example.com": "e2e_override::override_with_unknown_target_is_denied",
    "viewer-not-admin@example.com": "e2e_override::override_by_a_caller_without_the_admin_role_is_denied_and_audited",
    "viewer-of-owner@example.com": "e2e_override::only_an_owner_gets_a_view_as_session_of_an_owner",
    "viewer-disabled@example.com": "e2e_override::override_is_inert_when_disabled",
    "roles-stall@example.com": "e2e_refresh::refresh_answers_within_the_client_budget_when_identity_hangs",
}

NO_TENANT_USER = "no-tenant@example.com"
OTHER_TENANT_USER = "other-tenant@example.com"

# Brokered IdP alias -> its upstream user. Each IdP gets its own user: a second
# IdP login with the address of an existing user stops at Keycloak's account
# linking page.
BROKERED_IDPS = {
    "corp": "corp-user@example.com",
    "social": "social-user@example.org",
    "stray": "stray-user@example.net",
}
UPSTREAM_CLIENT = "insight-upstream"
UPSTREAM_CLIENT_SECRET = "insight-upstream-dev-secret"
KC_INTERNAL_BASE = "http://localhost:8080"


def _test_user(email: str, password: str, tenant_id: str | None) -> dict:
    local = email.split("@", 1)[0]
    attributes = {"org_unit": ["development"]}
    if tenant_id is not None:
        attributes["tenant_id"] = [tenant_id]
    return {
        "username": email,
        "email": email,
        "firstName": local,
        "lastName": "e2e",
        "enabled": True,
        "emailVerified": True,
        "credentials": [{"type": "password", "value": password, "temporary": False}],
        "attributes": attributes,
    }


def _upstream_realm(name: str, brokered_realm: str, kc_base: str, password: str) -> dict:
    return {
        "realm": name,
        "enabled": True,
        "sslRequired": "none",
        "clients": [
            {
                "clientId": UPSTREAM_CLIENT,
                "secret": UPSTREAM_CLIENT_SECRET,
                "publicClient": False,
                "standardFlowEnabled": True,
                "directAccessGrantsEnabled": False,
                "redirectUris": [f"{kc_base}/realms/{brokered_realm}/broker/*"],
            }
        ],
        "users": [
            {
                "username": email,
                "email": email,
                "firstName": email.split("@", 1)[0],
                "lastName": "upstream",
                "enabled": True,
                "emailVerified": True,
                "credentials": [{"type": "password", "value": password, "temporary": False}],
            }
            for email in BROKERED_IDPS.values()
        ],
    }


def _brokered_idp(alias: str, upstream_realm: str, kc_base: str) -> dict:
    endpoints = "protocol/openid-connect"
    return {
        "alias": alias,
        "providerId": "keycloak-oidc",
        "enabled": True,
        "trustEmail": True,
        "config": {
            "authorizationUrl": f"{kc_base}/realms/{upstream_realm}/{endpoints}/auth",
            "tokenUrl": f"{KC_INTERNAL_BASE}/realms/{upstream_realm}/{endpoints}/token",
            "clientId": UPSTREAM_CLIENT,
            "clientSecret": UPSTREAM_CLIENT_SECRET,
            "clientAuthMethod": "client_secret_post",
            "defaultScope": "openid email profile",
            "syncMode": "FORCE",
            "validateSignature": "false",
        },
    }


def _brokered_idp_mappers(alias: str, tenant_id: str) -> list[dict]:
    return [
        {
            "name": f"{alias}-tenant",
            "identityProviderAlias": alias,
            "identityProviderMapper": "hardcoded-attribute-idp-mapper",
            "config": {"syncMode": "FORCE", "attribute": "tenant_id", "attribute.value": tenant_id},
        },
        {
            "name": f"{alias}-idp-sub",
            "identityProviderAlias": alias,
            "identityProviderMapper": "oidc-user-attribute-idp-mapper",
            "config": {"syncMode": "FORCE", "claim": "sub", "user.attribute": "idp_sub"},
        },
        {
            "name": f"{alias}-idp-sub-alias",
            "identityProviderAlias": alias,
            "identityProviderMapper": "hardcoded-attribute-idp-mapper",
            "config": {"syncMode": "FORCE", "attribute": "idp_sub_alias", "attribute.value": alias},
        },
    ]


CLAIM_CONFIG = {
    "jsonType.label": "String",
    "id.token.claim": "true",
    "access.token.claim": "true",
    "userinfo.token.claim": "true",
}
IDP_CLAIM_MAPPERS = [
    {
        "name": "idp_alias",
        "protocol": "openid-connect",
        "protocolMapper": "oidc-usersessionmodel-note-mapper",
        "consentRequired": False,
        "config": {"user.session.note": "identity_provider", "claim.name": "idp_alias", **CLAIM_CONFIG},
    },
    {
        "name": "idp_sub_alias",
        "protocol": "openid-connect",
        "protocolMapper": "oidc-usermodel-attribute-mapper",
        "consentRequired": False,
        "config": {"user.attribute": "idp_sub_alias", "claim.name": "idp_sub_alias", **CLAIM_CONFIG},
    },
]


def _brokered_realm(realm: dict, args: argparse.Namespace, tenant_id: str) -> dict:
    brokered = copy.deepcopy(realm)
    brokered["realm"] = args.brokered_realm
    brokered["users"] = []
    (client,) = [c for c in brokered["clients"] if c["clientId"] == "insight-authenticator"]
    client["redirectUris"] = [args.brokered_redirect]
    client["protocolMappers"] += IDP_CLAIM_MAPPERS
    brokered["identityProviders"] = [_brokered_idp(alias, args.upstream_realm, args.kc_base) for alias in BROKERED_IDPS]
    brokered["identityProviderMappers"] = []
    for alias in BROKERED_IDPS:
        brokered["identityProviderMappers"] += _brokered_idp_mappers(alias, tenant_id)
    return brokered


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--realm", required=True, help="insight-seed-realm output JSON")
    parser.add_argument("--out-dir", required=True, help="Keycloak import directory")
    parser.add_argument("--second-realm", required=True, help="Name of the user-less second realm")
    parser.add_argument("--backchannel-url", required=True, help="insight-authenticator back-channel logout URL")
    parser.add_argument("--access-token-lifespan", type=int, required=True, help="Realm access-token lifespan, seconds")
    parser.add_argument("--brokered-realm", required=True, help="Name of the realm that brokers the upstream realm")
    parser.add_argument("--upstream-realm", required=True, help="Name of the realm the brokered IdPs point at")
    parser.add_argument(
        "--brokered-redirect", required=True, help="Callback of the authenticator on the brokered realm"
    )
    parser.add_argument("--kc-base", required=True, help="Keycloak origin as the browser reaches it")
    parser.add_argument("--other-tenant-id", required=True, help="Tenant UUID of the other-tenant test user")
    args = parser.parse_args()

    realm = json.loads(Path(args.realm).read_text())

    realm["accessTokenLifespan"] = args.access_token_lifespan

    (client,) = [c for c in realm["clients"] if c["clientId"] == "insight-authenticator"]
    client.setdefault("attributes", {}).update(
        {"backchannel.logout.url": args.backchannel_url, "backchannel.logout.session.required": "true"}
    )

    seed_user = realm["users"][0]
    password = seed_user["credentials"][0]["value"]
    tenant_id = seed_user["attributes"]["tenant_id"][0]
    realm["users"].extend(_test_user(email, password, tenant_id) for email in TEST_USERS)
    realm["users"].append(_test_user(NO_TENANT_USER, password, None))
    realm["users"].append(_test_user(OTHER_TENANT_USER, password, args.other_tenant_id))

    second = copy.deepcopy(realm)
    second["realm"] = args.second_realm
    second["users"] = []

    brokered = _brokered_realm(realm, args, tenant_id)
    upstream = _upstream_realm(args.upstream_realm, args.brokered_realm, args.kc_base, password)

    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "realm-insight.json").write_text(json.dumps(realm, indent=2, sort_keys=True) + "\n")
    (out_dir / f"realm-{args.second_realm}.json").write_text(json.dumps(second, indent=2, sort_keys=True) + "\n")
    for extra in (brokered, upstream):
        (out_dir / f"realm-{extra['realm']}.json").write_text(json.dumps(extra, indent=2, sort_keys=True) + "\n")


if __name__ == "__main__":
    main()
