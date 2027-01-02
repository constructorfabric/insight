"""
Demo persons + team profiles.

The 25-person organisation that the seed script populates: one CEO
above 4 team leads (development, sales, HR, support), each with 5 ICs.
The development-team lead's email is `DEV_USER_EMAIL`; the other 24
persons get deterministic `email_<team>_<NN>@company.nonpresent`
addresses.

A 26th person, the ADMIN OPERATOR, is in the roster but not in the
organisation: no team, no place in the org chart, no activity. It exists
so the admin-gated API surface has a caller, and it is kept outside the
org so that granting it cannot move a single metric or change what any
other person can see. See `build_roster`.

That roster is a fixture, so it is also FIXED: `build_roster` is the
committed one and nothing may renumber it. A stand that needs a bigger
organisation asks for one with `SEED_ORG_HEADCOUNT`, and
`build_seeded_roster` appends the extra people (see `scale.py`) after the
committed 26 rather than rebuilding them.

`TEAM_PROFILES` below maps a per-team source-type to a numeric
multiplier (0 = no rows; 1 = baseline; >1 = heavier). The row
generators consult these weights to decide which bronze rows a given
person produces and at what volume.
"""

from __future__ import annotations

import datetime as _dt
import os
import uuid
from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field, replace

from . import config

# The dev lead's UUID matches the value the original dev-compose.sh seed
# inserts, so re-runs across both scripts converge on the same row.
# Default tenant for the demo organisation. Mirrors TENANT_DEFAULT_ID in
# docker-compose.yml and `keycloak_realm`.
TENANT_DEFAULT = "00000000-df51-5b42-9538-d2b56b7ee953"

# A SECOND tenant: three callers and the twins of some demo persons.
#
# The caller (`OTHER_TENANT_PERSON_UUID`) signs in and must be refused. It has no
# team, no org-chart edge and no activity. The reader
# (`OTHER_TENANT_READER_UUID`) is the lead above every twin. The operator
# (`OTHER_TENANT_OPERATOR_UUID`) holds the `admin` grant of this tenant only.
#
# A twin carries the email of a demo person and the same connector sources, but
# its own person ID and its own activity. Gold and the API must keep the two
# tenants apart although every source ID, address and vendor ID is shared.
TENANT_OTHER = "11111111-1111-4111-8111-111111111111"
OTHER_TENANT_PERSON_UUID = "dddddddd-0000-0000-0000-000000000001"
# Top of the second tenant's org chart, so it sees every twin. Twins do not sign in.
OTHER_TENANT_READER_UUID = "dddddddd-0000-0000-0000-000000000002"
OTHER_TENANT_OPERATOR_UUID = "dddddddd-0000-0000-0000-000000000003"

# INVARIANT: `docker-compose.yml` maps every lead tenant in the authenticator's
# `idp.local_login`, or its lead cannot sign in.
LEAD_TENANT_COUNT = 16


def lead_tenant(index: int) -> str:
    """The tenant ID of lead tenant `index`, counted from 1."""
    return f"1ead0000-0000-4000-8000-{index:012d}"


def lead_tenant_fixture(index: int) -> str:
    """The manifest fixture name of the lead of tenant `index`."""
    return f"lead_tenant_{index:02d}"


def lead_tenant_operator_fixture(index: int) -> str:
    """The manifest fixture name of the admin operator of tenant `index`."""
    return f"lead_tenant_{index:02d}_operator"


DEV_LEAD_UUID = "00000000-0000-0000-0000-000000000010"

CEO_UUID = "aaaaaaaa-0000-0000-0000-000000000001"
SALES_LEAD_UUID = "aaaaaaaa-0000-0000-0000-000000000020"
HR_LEAD_UUID = "aaaaaaaa-0000-0000-0000-000000000030"
SUPPORT_LEAD_UUID = "aaaaaaaa-0000-0000-0000-000000000040"

# The admin operator (see `ADMIN_ROLE_NAME`). Its own `cccccccc-` block rather
# than an `aaaaaaaa-` lead slot, because it is not a member of the organisation.
ADMIN_OPERATOR_UUID = "cccccccc-0000-0000-0000-000000000001"

# Name of the `identity.roles` row the operator is granted. The row itself is
# created by the identity-resolution migrations, not by this seed.
ADMIN_ROLE_NAME = "admin"

# Author for every dev-seed observation (the nil UUID == "system").
AUTHOR_PERSON_UUID = config.SYSTEM_AUTHOR_ID

# Fixed insight_source_id used by every dev-seed observation and org-chart
# edge. Matches what the original
# dev-compose.sh seed used so the persons unique-key absorbs both.
DEV_SEED_SOURCE_ID = "00000000-0000-0000-0000-000000000001"
DEV_SEED_SOURCE_TYPE = "dev-seed"

# `org_chart` rows MUST use this source_type — the identity service's
# visibility CTE walks org_chart only where insight_source_type matches
# its configured `org_chart_source_type` (default 'bamboohr').
# See VisibilityService + Sql.Visibility.IsTargetInVisibleSet.
ORG_CHART_SOURCE_TYPE = "bamboohr"

_TEAM_INDEX: dict[str, int] = {"development": 1, "sales": 2, "hr": 3, "support": 4}


def _ic_uuid(team_id: int, n: int) -> str:
    """Build the IC UUID for the n-th IC on the given team."""
    return f"bbbbbbbb-0000-0000-0000-0000000{team_id}000{n}"


@dataclass(frozen=True)
class Person:
    uuid: str
    email: str
    team: str | None  # None for the CEO and the admin operator
    role: str  # "ceo" | "lead" | "ic" | "admin"
    parent_uuid: str | None  # report-to chain; None = no org_chart edge
    first_name: str = ""  # assigned deterministically in build_roster
    last_name: str = ""

    @property
    def display_name(self) -> str:
        return f"{self.first_name} {self.last_name}".strip()


# Deterministic human names, assigned by roster build-order index so re-runs
# are stable. Seeded into MariaDB `identity.persons` (value_type=display_name/
# first_name/last_name) so the UI shows names instead of falling back to email.
_FIRST_NAMES = [
    "Ava",
    "Liam",
    "Maya",
    "Noah",
    "Zoe",
    "Ethan",
    "Aria",
    "Leo",
    "Nora",
    "Kai",
    "Ivy",
    "Owen",
    "Mila",
    "Ezra",
    "Luna",
    "Finn",
    "Ruby",
    "Milo",
    "Sage",
    "Cole",
    "Iris",
    "Jude",
    "Elle",
    "Reid",
    "Wren",
    "Beau",
    "Faye",
    "Cruz",
    "Tess",
    "Rhys",
]
_LAST_NAMES = [
    "Carter",
    "Nguyen",
    "Patel",
    "Rivera",
    "Brooks",
    "Okafor",
    "Meyer",
    "Sato",
    "Flores",
    "Haas",
    "Kelly",
    "Novak",
    "Reyes",
    "Park",
    "Bauer",
    "Costa",
    "Lund",
    "Amari",
    "Dixon",
    "Frost",
    "Grant",
    "Hale",
    "Ivers",
    "Jansen",
    "Keir",
    "Lowe",
    "Mora",
    "Nash",
    "Okeefe",
    "Pratt",
]


def _name_at(index: int) -> tuple[str, str]:
    return (
        _FIRST_NAMES[index % len(_FIRST_NAMES)],
        _LAST_NAMES[index % len(_LAST_NAMES)],
    )


@dataclass(frozen=True)
class TeamProfile:
    name: str
    # Per-source-type activity weight. 0 = no rows. 1 = baseline.
    # Generators use these as direct multipliers on per-day Poisson
    # means.
    weights: dict[str, float] = field(default_factory=dict)


TEAM_PROFILES: dict[str, TeamProfile] = {
    "development": TeamProfile(
        name="development",
        weights={
            "github": 1.5,
            "jira": 0.8,
            "slack": 0.8,
            "m365": 0.6,
            "zoom": 0.6,
            "gmail": 0.4,
            "bamboohr": 0.6,
            "outline": 1.2,
            "cursor": 1.2,
            "claude_team": 1.0,
            "chatgpt": 0.6,
        },
    ),
    "sales": TeamProfile(
        name="sales",
        weights={
            "hubspot": 1.5,
            "slack": 0.8,
            "m365": 1.0,
            "zoom": 1.2,
            "gmail": 1.2,
            "bamboohr": 0.4,
            "outline": 0.6,
            "chatgpt": 0.6,
            "jira": 0.3,
        },
    ),
    "hr": TeamProfile(
        name="hr",
        weights={
            "slack": 0.6,
            "m365": 0.8,
            "zoom": 0.6,
            "gmail": 0.8,
            "bamboohr": 1.5,
            "outline": 1.0,
            "jira": 0.5,
            "chatgpt": 0.4,
        },
    ),
    "support": TeamProfile(
        name="support",
        weights={
            "slack": 1.2,
            "m365": 0.8,
            "zoom": 0.5,
            "gmail": 0.8,
            "bamboohr": 0.4,
            "outline": 0.8,
            "jira": 1.3,
            # No Zendesk connector in the repo — support rows use this
            # placeholder data_source so the per-team distinction is visible.
            "zendesk-placeholder": 1.5,
            "chatgpt": 0.5,
            "claude_team": 0.6,
        },
    ),
}

COMPANY_EMAIL_SUFFIX = "company.nonpresent"


def build_email(person: str) -> str:
    return f"{person}@{COMPANY_EMAIL_SUFFIX}".lower()


def build_roster(dev_user_email: str) -> list[Person]:
    """The 25-person organisation anchored on `dev_user_email`, plus the operator."""
    if not dev_user_email:
        raise ValueError("DEV_USER_EMAIL is required to build the roster.")

    ceo = Person(
        uuid=CEO_UUID,
        email=build_email("email_ceo"),
        team=None,
        role="ceo",
        parent_uuid=None,
    )

    leads: list[Person] = [
        Person(
            uuid=DEV_LEAD_UUID,
            email=dev_user_email,
            team="development",
            role="lead",
            parent_uuid=CEO_UUID,
        ),
        Person(
            uuid=SALES_LEAD_UUID,
            email=build_email("email_sales_lead"),
            team="sales",
            role="lead",
            parent_uuid=CEO_UUID,
        ),
        Person(
            uuid=HR_LEAD_UUID,
            email=build_email("email_hr_lead"),
            team="hr",
            role="lead",
            parent_uuid=CEO_UUID,
        ),
        Person(
            uuid=SUPPORT_LEAD_UUID,
            email=build_email("email_support_lead"),
            team="support",
            role="lead",
            parent_uuid=CEO_UUID,
        ),
    ]

    ics: list[Person] = []
    for lead in leads:
        assert lead.team is not None
        tid = _TEAM_INDEX[lead.team]
        for n in range(1, 6):
            ics.append(
                Person(
                    uuid=_ic_uuid(tid, n),
                    email=build_email(f"email_{lead.team}_{n:02d}"),
                    team=lead.team,
                    role="ic",
                    parent_uuid=lead.uuid,
                )
            )

    # The admin operator: an account that ADMINISTERS the product rather than a
    # person the product measures. Deliberately outside the organisation, and
    # both fields below are load-bearing rather than incidental:
    #
    #   parent_uuid=None  `seed_org_chart` emits an edge only for a person with
    #                     a parent, so this produces NO org_chart row in either
    #                     direction — nobody reports to the operator and the
    #                     operator reports to nobody. Their own `/v1/subchart`
    #                     is an empty forest, and no other person's view moves.
    #   team=None         every activity generator skips a teamless person, so
    #                     the operator contributes no activity rows and cannot
    #                     shift a metric.
    #
    # Together those keep the operator invisible to every existing assertion.
    # The CEO is teamless too, but IS in the org chart as a parent; this one is
    # absent from it entirely.
    admin_operator = Person(
        uuid=ADMIN_OPERATOR_UUID,
        email=build_email("email_admin_operator"),
        team=None,
        role="admin",
        parent_uuid=None,
    )

    # Assign deterministic names by build-order index (CEO, leads, ICs, then the
    # operator). The operator goes LAST so adding it cannot renumber anybody:
    # the index drives `_name_at`, and inserting it earlier would rename all 25
    # existing people and churn every display name in the seeded data.
    return [
        replace(p, first_name=fn, last_name=ln)
        for i, p in enumerate([ceo, *leads, *ics, admin_operator])
        for fn, ln in [_name_at(i)]
    ]


#: What `build_roster` returns; re-exported from `config`, which owns it.
CANONICAL_ROSTER_SIZE = config.CANONICAL_ROSTER_SIZE


def build_seeded_roster(dev_user_email: str, headcount: int) -> list[Person]:
    """The roster a seed run writes: the committed one, or a grown one.

    Every writer parses `SEED_ORG_HEADCOUNT` at its own boundary and passes the
    resulting int here, so raw environment state never reaches roster
    construction.

    The default path returns `build_roster`'s own object and does not import
    `scale`: a stand that did not ask to grow must get byte-identical data to
    the one CI asserts against.
    """
    base = build_roster(dev_user_email)
    if headcount in (config.DEFAULT_ORG_HEADCOUNT, CANONICAL_ROSTER_SIZE):
        return base

    # INVARIANT: imported inside the branch — the committed path must not run
    # scale.py's import-time work.
    from .scale import extend_roster

    return extend_roster(base, headcount)


def build_other_tenant_roster() -> list[Person]:
    """The second tenant's sign-in personas: the refused caller, the twins' reader and the operator.

    Returned as its own roster rather than appended to `build_roster` so the
    demo organisation is untouched — the names in that list are assigned by
    build-order index, and anything inserted into it renames people and churns
    every display name in the seeded data.

    Their name is fixed rather than drawn from `_name_at`, for the same reason.
    """
    return [
        Person(
            uuid=OTHER_TENANT_PERSON_UUID,
            email=build_email("email_other_tenant_lead"),
            team=None,
            role="lead",
            parent_uuid=None,
            first_name="Vera",
            last_name="Kovac",
        ),
        Person(
            uuid=OTHER_TENANT_READER_UUID,
            email=build_email("email_other_tenant_reader"),
            team=None,
            role="lead",
            parent_uuid=None,
            first_name="Ivo",
            last_name="Marek",
        ),
        Person(
            uuid=OTHER_TENANT_OPERATOR_UUID,
            email=build_email("email_other_tenant_operator"),
            team=None,
            role="admin",
            parent_uuid=None,
            first_name="Oskar",
            last_name="Lind",
        ),
    ]


def build_lead_tenant_roster() -> list[tuple[str, Person]]:
    """Each lead tenant with its one lead, in index order.

    The name is fixed rather than drawn from `_name_at`, like the second tenant's.
    """
    return [
        (
            lead_tenant(index),
            Person(
                uuid=f"1ead0000-0000-0000-0000-{index:012d}",
                email=build_email(f"email_lead_tenant_{index:02d}"),
                team=None,
                role="lead",
                parent_uuid=None,
                first_name="Lead",
                last_name=f"Tenant {index:02d}",
            ),
        )
        for index in range(1, LEAD_TENANT_COUNT + 1)
    ]


def build_lead_tenant_operator_roster() -> list[tuple[str, Person]]:
    """Each lead tenant with its one admin operator, in index order.

    The operator makes a spec's account bindings in its own tenant. Like the
    stand's admin operator, it has no team and no org-chart edge, so it moves
    no metric and no visibility.
    """
    return [
        (
            lead_tenant(index),
            Person(
                uuid=f"1ead0000-0000-0000-0001-{index:012d}",
                email=build_email(f"email_lead_tenant_{index:02d}_operator"),
                team=None,
                role="admin",
                parent_uuid=None,
                first_name="Operator",
                last_name=f"Tenant {index:02d}",
            ),
        )
        for index in range(1, LEAD_TENANT_COUNT + 1)
    ]


# INVARIANT: after every other observation of a twin's email, in either tenant.
# Both tenants' source observations share one dbt-run timestamp, so a code path
# that picks "the latest person for an email" across tenants picks the twin on
# every run (#4485) instead of on a tie.
TWIN_EMAIL_OBSERVED_AT = _dt.datetime(2099, 1, 1, tzinfo=_dt.UTC)


def twin_uuid(person_uuid: str) -> str:
    """The person ID of a demo person's twin in `TENANT_OTHER`."""
    return str(uuid.uuid5(uuid.NAMESPACE_OID, f"tenant-twin:{person_uuid}"))


def twinned_persons(roster: Sequence[Person]) -> list[Person]:
    """The demo persons that get a twin: each team lead and the first IC of each team."""
    first_ic: dict[str, Person] = {}
    for person in roster:
        if person.role == "ic" and person.team is not None:
            first_ic.setdefault(person.team, person)
    return [p for p in roster if p.role == "lead"] + list(first_ic.values())


def build_twin_roster(roster: Sequence[Person]) -> list[Person]:
    """The twins in `TENANT_OTHER` of `twinned_persons(roster)`.

    INVARIANT: a twin keeps the email, team and role of its original. Only the
    person ID differs, and that ID seeds the generators, so the twin's activity
    differs too.
    """
    twinned = twinned_persons(roster)
    twinned_ids = {p.uuid for p in twinned}
    return [
        replace(
            person,
            uuid=twin_uuid(person.uuid),
            parent_uuid=twin_uuid(person.parent_uuid)
            if person.parent_uuid in twinned_ids
            else OTHER_TENANT_READER_UUID,
        )
        for person in twinned
    ]


def activity_tenants(env: Mapping[str, str]) -> tuple[str, ...]:
    """Every tenant with generated activity: the stand tenant, then `TENANT_OTHER` if on.

    The lead tenants hold identity rows only and are not in this tuple.
    """
    tenant = config.parse_tenant_id(env)
    if config.cross_tenant_fixture_enabled(env):
        return (tenant, TENANT_OTHER)
    return (tenant,)


def build_other_tenant_org(roster: Sequence[Person]) -> list[Person]:
    """The second tenant's organisation: the reader on top, then the twins.

    INVARIANT: the persons-seed builds the org chart from the BambooHR supervisor
    chain, so the reader must be an employee for the twins to report to it.
    """
    reader = next(p for p in build_other_tenant_roster() if p.uuid == OTHER_TENANT_READER_UUID)
    return [reader, *build_twin_roster(roster)]


def get_dev_user_email() -> str:
    """Resolve the dev user's email, honouring DEV_USER_EMAIL."""
    val = os.environ.get("DEV_USER_EMAIL", "").strip().lower()
    if not val:
        raise SystemExit(
            "ERROR: DEV_USER_EMAIL must be set in the seed environment.\n"
            "       It anchors the development team lead in the demo roster."
        )
    return val


def get_login_id_pairs(roster: list[Person]) -> list[tuple[str, str]]:
    """Resolve the `(person_uuid, external_id)` pairs to seed as
    `value_type='id'` login-bootstrap observations.

    `keycloak_realm` sets EVERY realm user's Keycloak `id` to that person's
    OWN roster UUID (`"id": person.uuid`), and Keycloak issues `sub` equal to
    the user's internal id verbatim — so every seeded persona's external id
    IS their own roster uuid, and the whole roster can log in (matching the
    realm, which seeds all of them). Getting this wrong means the
    login-bootstrap 403s: the seeded `value_type='id'` row would carry a
    value the id_token never presents.
    """
    return [(p.uuid, p.uuid) for p in roster]


def get_idp_source_type() -> str:
    """Resolve the login IdP's identity-resolution source_type, honouring
    IDP_SOURCE_TYPE — MUST match the authenticator's `idp.source_type`, or the
    dev-lead's seeded value_type='id' row won't be the one the login-bootstrap
    lookup finds."""
    return os.environ.get("IDP_SOURCE_TYPE", "keycloak").strip() or "keycloak"
