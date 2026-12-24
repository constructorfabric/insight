"""Generate the `insight` Keycloak realm from the seeded 25-person org.

Built from the SAME roster the database seed writes (`profiles.build_seeded_roster`),
so every user in the realm matches a row in `identity.persons`, and emits an
importable Keycloak realm JSON: 26 users (the 25-person org plus the admin
operator), the `insight` + `insight-authenticator` clients, their 6 shared
protocol mappers, the 4 team groups + `executive` + `operations`, and the 3
realm roles.

It lives in this package rather than beside the compose Keycloak assets it
feeds precisely because of that shared roster: a realm and a person table that
disagree produce a login that authenticates and then resolves to nobody. One
module owns the roster; everything derived from it imports it normally.

It also writes the same roster as a chart values overlay (`--values-out`):
the `localLoginUsers` of one realm. The chart then renders those users in the
tenant realm. The overlay holds no password.

Usage, from the tool directory (`src/ingestion/tools/seed`):

    python3 -m insight_seed.keycloak_realm --out <path>/realm-insight.generated.json
    python3 -m insight_seed.keycloak_realm --values-out <path>/local-login-users.yaml
"""

from __future__ import annotations

import argparse
import json
import os
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from . import config
from .profiles import (
    TENANT_OTHER,
    Person,
    build_lead_tenant_operator_roster,
    build_lead_tenant_roster,
    build_other_tenant_roster,
    build_seeded_roster,
    get_dev_user_email,
)

REALM_NAME = "insight"
# Every seeded user's login credential. An internet-reachable stand MUST set
# INSIGHT_SEED_PERSONA_PASSWORD here, and TEST_STAND_PERSONA_PASSWORD in CI.
_RAW_ENV_PASSWORD = os.environ.get(config.PERSONA_PASSWORD_ENV)
# SAFETY: absent means "local stand, use the default"; set-but-unusable means the operator
# meant to supply one and did not — that must refuse, not fall back to a committed literal.
_ENV_PASSWORD = None if _RAW_ENV_PASSWORD is None else _RAW_ENV_PASSWORD.strip()
if _ENV_PASSWORD is not None and len(_ENV_PASSWORD) < 16:
    # A short/common value would also poison the manifest's substring scrub
    # (_FORBIDDEN_LITERALS) and fail every seed at its final write.
    raise ValueError(
        "INSIGHT_SEED_PERSONA_PASSWORD must be at least 16 characters; "
        "unset it entirely to use the local-stand default"
    )
DEV_PASSWORD = (
    _ENV_PASSWORD or "insight-dev"
)  # RULE-DEFAULTS-OK: documented constant for local/compose stands whose Keycloak is not reachable from outside

# The 4 team org units, plus `executive` for the CEO and `operations` for the
# admin operator. Every user is placed in the group matching their org unit, so
# a value missing here makes the realm import fail on an unknown group.
TEAMS = ["development", "sales", "hr", "support", "executive", "operations"]

# Org unit for the admin operator. Its own unit rather than `executive`: the
# operator administers the product and is not a member of the organisation
# being measured, and putting it in with the CEO would say otherwise.
OPERATOR_ORG_UNIT = "operations"

REALM_ROLES = ["insight-admin", "insight-lead", "insight-member"]

# Person.role -> realm roles the user is granted. Indexed directly, so a roster
# role missing from this table is a KeyError at generation time rather than a
# user who silently logs in with no roles.
_ROLE_TO_REALM_ROLES: dict[str, list[str]] = {
    "ceo": ["insight-admin", "insight-lead"],
    "lead": ["insight-lead"],
    "ic": ["insight-member"],
    # The admin operator. `insight-admin` here is for consistency with the CEO
    # and for the SPA's benefit — it is NOT what admits the operator to the
    # admin API. That gate reads an active `admin` row in `identity.person_roles`
    # and never looks at a realm role; the seed writes that row separately.
    "admin": ["insight-admin"],
}


def _org_unit(person: Person) -> str:
    """Team name, or the unit for the two people who have no team."""
    if person.team is not None:
        return person.team
    return OPERATOR_ORG_UNIT if person.role == "admin" else "executive"


def _protocol_mappers(tenant_id: str) -> list[dict[str, Any]]:
    """The 6 shared mappers, identical on both clients (Input table)."""
    common = {
        "id.token.claim": "true",
        "access.token.claim": "true",
        "userinfo.token.claim": "true",
    }
    return [
        {
            # The authenticator reads this single-string claim — one and only
            # one tenant per token — and it becomes the gateway JWT's `tenant_id`.
            #
            # Read from the USER, not hardcoded on the client, so the realm can
            # hold people in more than one tenant. A hardcoded value gives every
            # persona the same tenant, which makes cross-tenant refusal
            # unobservable: there is no caller who should be refused, so a
            # service ignoring `tenant_id` entirely would pass. Same mapper
            # shape as `org_unit` below, which has always been per-user.
            #
            # `_user` sets the attribute on every user and refuses to emit one
            # without it — a user missing it would get a token with no tenant
            # and fail at login, which is a worse failure than a build error.
            "name": "tenant_id",
            "protocol": "openid-connect",
            "protocolMapper": "oidc-usermodel-attribute-mapper",
            "consentRequired": False,
            "config": {
                **common,
                "user.attribute": "tenant_id",
                "claim.name": "tenant_id",
                "jsonType.label": "String",
            },
        },
        {
            "name": "idp_sub",
            "protocol": "openid-connect",
            "protocolMapper": "oidc-usermodel-attribute-mapper",
            "consentRequired": False,
            "config": {
                **common,
                "user.attribute": "idp_sub",
                "claim.name": "idp_sub",
                "jsonType.label": "String",
            },
        },
        {
            "name": "org_unit",
            "protocol": "openid-connect",
            "protocolMapper": "oidc-usermodel-attribute-mapper",
            "consentRequired": False,
            "config": {
                **common,
                "user.attribute": "org_unit",
                "claim.name": "org_unit",
                "jsonType.label": "String",
            },
        },
        {
            "name": "groups",
            "protocol": "openid-connect",
            "protocolMapper": "oidc-group-membership-mapper",
            "consentRequired": False,
            "config": {**common, "claim.name": "groups", "full.path": "false"},
        },
        {
            "name": "roles",
            "protocol": "openid-connect",
            "protocolMapper": "oidc-usermodel-realm-role-mapper",
            "consentRequired": False,
            "config": {
                **common,
                "claim.name": "roles",
                "jsonType.label": "String",
                "multivalued": "true",
            },
        },
        {
            "name": "aud-insight",
            "protocol": "openid-connect",
            "protocolMapper": "oidc-audience-mapper",
            "consentRequired": False,
            "config": {
                "id.token.claim": "false",
                "access.token.claim": "true",
                "included.client.audience": "insight",
            },
        },
    ]


def _client_insight(tenant_id: str) -> dict[str, Any]:
    return {
        "clientId": "insight",
        "publicClient": True,
        "protocol": "openid-connect",
        "standardFlowEnabled": True,
        "directAccessGrantsEnabled": True,
        "serviceAccountsEnabled": False,
        # localhost:3000 = the compose frontend's callback (SPA does the OIDC
        # code+PKCE flow directly). localhost:8080 kept for the orbstack/SPA
        # host that shares this realm.
        "redirectUris": ["http://localhost:3000/callback", "http://localhost:8080/callback"],
        "webOrigins": ["+"],
        "attributes": {"pkce.code.challenge.method": "S256"},
        "protocolMappers": _protocol_mappers(tenant_id),
    }


def _client_insight_authenticator(
    tenant_id: str, redirect_uris: list[str], secret: str
) -> dict[str, Any]:
    return {
        "clientId": "insight-authenticator",
        "publicClient": False,
        "protocol": "openid-connect",
        "secret": secret,
        "standardFlowEnabled": True,
        "directAccessGrantsEnabled": False,
        "serviceAccountsEnabled": False,
        # The nginx+auth authenticator does the server-side code exchange and
        # sets the __Host-sid cookie at the callback, so the redirect must be the
        # browser-facing SPA/gateway origin (NOT the authenticator's own :8083).
        # Compose: the Vite SPA (:3000) and the gateway edge (:8080), both of
        # which proxy /auth to the authenticator. k8s passes its ingress host.
        "redirectUris": redirect_uris,
        "webOrigins": [],
        "protocolMappers": _protocol_mappers(tenant_id),
    }


def _user(person: Person, tenant_id: str) -> dict[str, Any]:
    org_unit = _org_unit(person)
    # Refused rather than defaulted: a user whose `tenant_id` attribute is
    # missing logs in and gets a token with no tenant claim, which fails deep
    # inside the authenticator with nothing pointing back here. A realm that
    # will not build is the cheaper failure.
    if not tenant_id:
        raise ValueError(f"{person.email}: no tenant_id — every realm user must carry one")
    return {
        "id": person.uuid,
        "username": person.email,
        "email": person.email,
        "firstName": person.first_name,
        "lastName": person.last_name,
        "enabled": True,
        "emailVerified": True,
        "credentials": [{"type": "password", "value": DEV_PASSWORD, "temporary": False}],
        "attributes": {
            "org_unit": [org_unit],
            "tenant_id": [tenant_id],
            "idp_sub": [person.uuid],
        },
        "groups": [f"/{org_unit}"],
        "realmRoles": _ROLE_TO_REALM_ROLES[person.role],
    }


DEFAULT_AUTHENTICATOR_REDIRECTS = [
    "http://localhost:3000/auth/callback",  # compose Vite SPA origin
    "http://localhost:8080/auth/callback",  # compose gateway edge (curl/e2e)
]
DEFAULT_AUTHENTICATOR_SECRET = "insight-authenticator-dev-secret"


def _user_profile() -> dict[str, Any]:
    attributes: list[dict[str, Any]] = [
        {
            "name": "username",
            "displayName": "${username}",
            "validations": {
                "length": {"min": 3, "max": 255},
                "username-prohibited-characters": {},
                "up-username-not-idn-homograph": {},
            },
            "permissions": {"view": ["admin", "user"], "edit": ["admin", "user"]},
            "multivalued": False,
        },
        {
            "name": "email",
            "displayName": "${email}",
            "validations": {"length": {"max": 255}, "email": {}},
            "required": {"roles": ["user"]},
            "permissions": {"view": ["admin", "user"], "edit": ["admin", "user"]},
            "multivalued": False,
        },
        {
            "name": "firstName",
            "displayName": "${firstName}",
            "validations": {
                "length": {"max": 255},
                "person-name-prohibited-characters": {},
            },
            "required": {"roles": ["user"]},
            "permissions": {"view": ["admin", "user"], "edit": ["admin", "user"]},
            "multivalued": False,
        },
        {
            "name": "lastName",
            "displayName": "${lastName}",
            "validations": {
                "length": {"max": 255},
                "person-name-prohibited-characters": {},
            },
            "required": {"roles": ["user"]},
            "permissions": {"view": ["admin", "user"], "edit": ["admin", "user"]},
            "multivalued": False,
        },
    ]

    return {
        "attributes": attributes,
        "groups": [
            {
                "name": "user-metadata",
                "displayHeader": "User metadata",
                "displayDescription": "Attributes, which refer to user metadata",
            }
        ],
        "unmanagedAttributePolicy": "ADMIN_EDIT",
    }


@dataclass(frozen=True)
class LocalLoginUser:
    """One entry of the chart's `localLoginUsers.<realm>` list."""

    id: str
    email: str
    first_name: str
    last_name: str
    org_unit: str

    def to_values(self) -> dict[str, str]:
        return {
            "id": self.id,
            "email": self.email,
            "firstName": self.first_name,
            "lastName": self.last_name,
            "orgUnit": self.org_unit,
        }


def build_local_login_users(dev_user_email: str, headcount: int) -> list[LocalLoginUser]:
    """The main-tenant roster as chart realm users. The second tenant is not in it."""
    roster = build_seeded_roster(dev_user_email, headcount)
    return [
        LocalLoginUser(
            id=person.uuid,
            email=person.email,
            first_name=person.first_name,
            last_name=person.last_name,
            org_unit=_org_unit(person),
        )
        for person in roster
    ]


def build_values_overlay(realm: str, users: list[LocalLoginUser]) -> dict[str, Any]:
    return {"localLoginUsers": {realm: [user.to_values() for user in users]}}


def build_realm(
    dev_user_email: str,
    tenant_id: str,
    authenticator_redirects: list[str],
    authenticator_secret: str,
    headcount: int,
) -> dict[str, Any]:
    roster = build_seeded_roster(dev_user_email, headcount)
    # The second tenant's single person, in the SAME realm. One realm because
    # the authenticator is configured with one issuer and one client — a second
    # realm would need a second authenticator. Tenancy is a claim, not an
    # identity provider, and this keeps the test of it honest: same login, same
    # client, same everything except the tenant the token carries.
    other_roster = build_other_tenant_roster()
    return {
        "realm": REALM_NAME,
        "enabled": True,
        "sslRequired": "none",
        "components": {
            "org.keycloak.userprofile.UserProfileProvider": [
                {
                    "providerId": "declarative-user-profile",
                    "subComponents": {},
                    "config": {"kc.user.profile.config": [json.dumps(_user_profile())]},
                }
            ]
        },
        "roles": {"realm": [{"name": name} for name in REALM_ROLES]},
        "groups": [{"name": team, "path": f"/{team}"} for team in TEAMS],
        "users": [
            *(_user(person, tenant_id) for person in roster),
            *(_user(person, TENANT_OTHER) for person in other_roster),
            *(_user(person, tenant) for tenant, person in build_lead_tenant_roster()),
            *(_user(person, tenant) for tenant, person in build_lead_tenant_operator_roster()),
        ],
        "clients": [
            _client_insight(tenant_id),
            _client_insight_authenticator(tenant_id, authenticator_redirects, authenticator_secret),
        ],
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", default=None, help="Output path for the compose realm JSON")
    parser.add_argument(
        "--values-out",
        default=None,
        help="Output path for the chart values overlay with localLoginUsers.<realm>",
    )
    parser.add_argument(
        "--realm",
        default=REALM_NAME,
        help="Realm name the values overlay keys its users by (default: %(default)s).",
    )
    parser.add_argument(
        "--dev-email",
        default=None,
        help=(
            "Roster-anchor email for the dev-lead persona. Falls back to DEV_USER_EMAIL when omitted."
        ),
    )
    parser.add_argument(
        "--authenticator-redirect",
        action="append",
        default=None,
        dest="authenticator_redirects",
        help=(
            "Registered redirect URI for the insight-authenticator (BFF) client. "
            "Repeatable. The nginx+auth authenticator sets the session cookie at "
            "the callback, so this must be the browser-facing SPA/gateway origin "
            "(e.g. http://localhost:3000/auth/callback in compose, or the ingress "
            "host + /auth/callback in k8s). Defaults to the compose origins."
        ),
    )
    parser.add_argument(
        "--authenticator-secret",
        default=DEFAULT_AUTHENTICATOR_SECRET,
        help="Confidential client secret for insight-authenticator (dev default).",
    )
    args = parser.parse_args()
    if args.out is None and args.values_out is None:
        parser.error("give --out, --values-out, or both")

    dev_user_email = args.dev_email if args.dev_email else get_dev_user_email()
    # Required, exactly as the seeder requires it — and read through the same
    # parser. A default here could mint realm users whose tenant claim matches
    # nothing the seed then writes: they would authenticate and resolve to
    # nobody, which is the failure this whole roster-sharing exists to avoid.
    # INVARIANT: the realm must describe the same roster the seed writes.
    try:
        headcount = config.parse_org_headcount(os.environ)
        tenant_id = config.parse_tenant_id(os.environ) if args.out is not None else ""
    except config.EnvContractError as exc:
        raise SystemExit(f"ERROR: cannot generate the realm.\n{exc}") from exc

    if args.out is not None:
        redirects = args.authenticator_redirects or DEFAULT_AUTHENTICATOR_REDIRECTS
        realm = build_realm(
            dev_user_email, tenant_id, redirects, args.authenticator_secret, headcount
        )
        _write_json(Path(args.out), realm)

    if args.values_out is not None:
        users = build_local_login_users(dev_user_email, headcount)
        # JSON is a subset of YAML, so helm reads this file as a values file.
        _write_json(Path(args.values_out), build_values_overlay(args.realm, users))


def _write_json(path: Path, document: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(document, indent=2, sort_keys=True) + "\n")


if __name__ == "__main__":
    main()
