"""
MariaDB identity seed: people, persons, org_chart, person_roles.

All UUIDs are stored as BINARY(16) in RFC 4122 big-endian — the
convention the identity-resolution service's schema uses.
"""

from __future__ import annotations

import datetime as _dt
import logging
import os
import uuid as uuid_mod
from collections.abc import Iterable, Iterator
from contextlib import contextmanager

import pymysql

from . import config
from .profiles import (
    ADMIN_ROLE_NAME,
    AUTHOR_PERSON_UUID,
    DEV_SEED_SOURCE_ID,
    DEV_SEED_SOURCE_TYPE,
    ORG_CHART_SOURCE_TYPE,
    OWNER_ROLE_NAME,
    TENANT_OTHER,
    TWIN_EMAIL_OBSERVED_AT,
    Person,
    build_lead_tenant_operator_roster,
    build_lead_tenant_roster,
    build_other_tenant_roster,
    build_seeded_roster,
    build_twin_roster,
    get_dev_user_email,
    get_idp_source_type,
    get_login_id_pairs,
)

LOG = logging.getLogger("seed.identity")

# Every row this module writes is marked as this seeder's own. Composed from the
# shared prefix rather than spelled out, because `preflight` matches on that
# prefix to tell demo rows from rows another writer owns — a reason that drifted
# out of the namespace would make the whole stand look foreign.
REASON_ROSTER = f"{config.SEED_REASON_PREFIX}demo roster"
_REASON_LOGIN_ID = f"{config.SEED_REASON_PREFIX}login id"
_REASON_NAMES = f"{config.SEED_REASON_PREFIX}demo names"
_REASON_ORG_CHART = f"{config.SEED_REASON_PREFIX}demo org-chart"
_REASON_ADMIN = f"{config.SEED_REASON_PREFIX}admin operator"


def _bin(u: str) -> bytes:
    """UUID string → 16 raw bytes, RFC 4122 big-endian."""
    return uuid_mod.UUID(u).bytes


@contextmanager
def _connect() -> Iterator[pymysql.connections.Connection]:
    target = config.parse_mariadb(os.environ, database=config.parse_identity_database(os.environ))
    conn = pymysql.connect(
        host=target.host,
        port=target.port,
        user=target.user,
        password=target.password,
        database=target.database,
        autocommit=False,
        cursorclass=pymysql.cursors.Cursor,
    )
    try:
        yield conn
        conn.commit()
    except Exception:
        conn.rollback()
        raise
    finally:
        conn.close()


#: One complete statement per value column, spelled out rather than composed.
#: `persons` is an EAV log — identifier-shaped values land in `value_id`, free
#: text in `value_full_text` — and a column name cannot be a bound parameter, so
#: the alternative is formatting one into the SQL. Two literals keep every
#: statement this module executes a constant, which is the only version a reader
#: (or a scanner) can confirm at a glance.
_EXISTS_BY_VALUE_ID = """
    SELECT 1 FROM persons
    WHERE insight_tenant_id = %s
      AND person_id = %s
      AND insight_source_type = %s
      AND insight_source_id = %s
      AND value_type = %s
      AND value_id = %s
    LIMIT 1
"""
_EXISTS_BY_VALUE_FULL_TEXT = """
    SELECT 1 FROM persons
    WHERE insight_tenant_id = %s
      AND person_id = %s
      AND insight_source_type = %s
      AND insight_source_id = %s
      AND value_type = %s
      AND value_full_text = %s
    LIMIT 1
"""
_EXISTS_SQL: dict[str, str] = {
    "value_id": _EXISTS_BY_VALUE_ID,
    "value_full_text": _EXISTS_BY_VALUE_FULL_TEXT,
}


def _observation_exists(
    cur: pymysql.cursors.Cursor,
    tenant_uuid: str,
    person_uuid: str,
    value_type: str,
    value_column: str,
    value: str,
) -> bool:
    """Whether this exact observation is already recorded.

    Checked explicitly rather than left to `INSERT IGNORE`, for the reason
    `seed_login_ids` documents at length: since migration 004 the unique key
    carries `created_at`, so a re-run's insert never collides and IGNORE stopped
    deduplicating anything. The logical key — ignoring `created_at` — is what
    makes a re-run a no-op.

    Indexing `_EXISTS_SQL` rather than validating a name: an unknown column is a
    `KeyError` before any statement exists, and the statement that does run was
    written out in full above.
    """
    cur.execute(
        _EXISTS_SQL[value_column],
        (
            _bin(tenant_uuid),
            _bin(person_uuid),
            DEV_SEED_SOURCE_TYPE,
            _bin(DEV_SEED_SOURCE_ID),
            value_type,
            value,
        ),
    )
    return cur.fetchone() is not None


def seed_persons(
    cur: pymysql.cursors.Cursor,
    tenant_uuid: str,
    roster: Iterable[Person],
    *,
    observed_at: _dt.datetime | None = None,
) -> int:
    """Insert one observation row per person (value_type='email'), at `observed_at` if given."""
    # The column is a naive UTC DATETIME(6).
    created_at = (
        None if observed_at is None else observed_at.astimezone(_dt.UTC).replace(tzinfo=None)
    )
    sql = """
        INSERT INTO persons (
            value_type, insight_source_type, insight_source_id,
            insight_tenant_id, value_id,
            person_id, author_person_id, reason, created_at
        ) VALUES (
            'email', %s, %s, %s, %s, %s, %s, %s, COALESCE(%s, UTC_TIMESTAMP(6))
        )
    """
    inserted = 0
    for p in roster:
        if _observation_exists(cur, tenant_uuid, p.uuid, "email", "value_id", p.email):
            continue
        cur.execute(
            sql,
            (
                DEV_SEED_SOURCE_TYPE,
                _bin(DEV_SEED_SOURCE_ID),
                _bin(tenant_uuid),
                p.email,
                _bin(p.uuid),
                _bin(AUTHOR_PERSON_UUID),
                REASON_ROSTER,
                created_at,
            ),
        )
        inserted += cur.rowcount
    return inserted


def seed_login_ids(
    cur: pymysql.cursors.Cursor,
    tenant_uuid: str,
    roster: Iterable[Person],
) -> int:
    """Insert `value_type='id'` login-bootstrap observations under the login
    IdP's source_type — the rows the authenticator's login-bootstrap resolve
    (`GET /internal/persons/by-external-id?source_type=...&external_id=...`)
    looks up. Without them a fresh dev/demo/CI stack can authenticate against
    the IdP but never resolves to a person (403 at callback).

    Every roster persona gets a row (see `profiles.get_login_id_pairs`): the
    Keycloak realm seeds the WHOLE roster, so every persona must get their
    own row here too, or logging in as anyone but the dev lead 403s despite
    Keycloak having authenticated them correctly.

    Idempotent via an explicit existence check per pair, NOT `INSERT IGNORE`:
    since migration 004 (now squashed into `000_baseline.sql`), `persons`'
    unique key is `(tenant, person, source_type, source_id, value_type,
    created_at)` — `created_at` replaced `value_hash` so the append-only
    observation log can record the same value re-observed at a different
    time. That means an `INSERT IGNORE` re-run with a fresh `created_at`
    never collides with the unique key and always inserts a new row. A plain
    existence check on the logical key (ignoring `created_at`) is what
    actually makes re-runs a no-op here.
    """
    source_type = get_idp_source_type()
    exists_sql = """
        SELECT 1 FROM persons
        WHERE insight_tenant_id = %s
          AND person_id = %s
          AND insight_source_type = %s
          AND insight_source_id = %s
          AND value_type = 'id'
          AND value_id = %s
        LIMIT 1
    """
    insert_sql = """
        INSERT INTO persons (
            value_type, insight_source_type, insight_source_id,
            insight_tenant_id, value_id,
            person_id, author_person_id, reason
        ) VALUES (
            'id', %s, %s, %s, %s, %s, %s, %s
        )
    """
    inserted = 0
    for person_uuid, external_id in get_login_id_pairs(list(roster)):
        cur.execute(
            exists_sql,
            (
                _bin(tenant_uuid),
                _bin(person_uuid),
                source_type,
                _bin(DEV_SEED_SOURCE_ID),
                external_id,
            ),
        )
        if cur.fetchone() is not None:
            continue
        cur.execute(
            insert_sql,
            (
                source_type,
                _bin(DEV_SEED_SOURCE_ID),
                _bin(tenant_uuid),
                external_id,
                _bin(person_uuid),
                _bin(AUTHOR_PERSON_UUID),
                _REASON_LOGIN_ID,
            ),
        )
        inserted += cur.rowcount
    return inserted


def seed_person_names(
    cur: pymysql.cursors.Cursor,
    tenant_uuid: str,
    roster: Iterable[Person],
) -> int:
    """Insert display_name / first_name / last_name observations per person.

    The identity service routes these value_types into `value_full_text`
    (not `value_id`) — see `route_value` in the service's `domain/seed.rs`.
    Without them the persons API returns empty names and the UI falls back
    to email.
    """
    sql = """
        INSERT INTO persons (
            value_type, insight_source_type, insight_source_id,
            insight_tenant_id, value_full_text,
            person_id, author_person_id, reason
        ) VALUES (
            %s, %s, %s, %s, %s, %s, %s, %s
        )
    """
    inserted = 0
    for p in roster:
        for value_type, value in (
            ("display_name", p.display_name),
            ("first_name", p.first_name),
            ("last_name", p.last_name),
        ):
            if not value:
                continue
            if _observation_exists(cur, tenant_uuid, p.uuid, value_type, "value_full_text", value):
                continue
            cur.execute(
                sql,
                (
                    value_type,
                    DEV_SEED_SOURCE_TYPE,
                    _bin(DEV_SEED_SOURCE_ID),
                    _bin(tenant_uuid),
                    value,
                    _bin(p.uuid),
                    _bin(AUTHOR_PERSON_UUID),
                    _REASON_NAMES,
                ),
            )
            inserted += cur.rowcount
    return inserted


def seed_people(
    cur: pymysql.cursors.Cursor,
    tenant_uuid: str,
    roster: Iterable[Person],
) -> int:
    sql = """
        INSERT IGNORE INTO people (
            insight_tenant_id, person_id, email, username,
            display_name, first_name, last_name, attributes, valid_from
        ) VALUES (
            %s, %s, %s, NULL, %s, %s, %s, JSON_OBJECT(), '2000-01-01 00:00:00'
        )
    """
    rows = [
        (
            _bin(tenant_uuid),
            _bin(person.uuid),
            person.email,
            person.display_name,
            person.first_name,
            person.last_name,
        )
        for person in roster
    ]
    cur.executemany(sql, rows)
    return cur.rowcount


def seed_org_chart(
    cur: pymysql.cursors.Cursor,
    tenant_uuid: str,
    roster: Iterable[Person],
) -> int:
    """One open-ended edge per non-CEO person."""
    sql = """
        INSERT IGNORE INTO org_chart (
            insight_tenant_id, insight_source_type, insight_source_id,
            child_person_id, parent_person_id,
            author_person_id, reason, valid_from
        ) VALUES (
            %s, %s, %s, %s, %s, %s, %s, '2000-01-01 00:00:00'
        )
    """
    rows = [
        (
            _bin(tenant_uuid),
            ORG_CHART_SOURCE_TYPE,
            _bin(DEV_SEED_SOURCE_ID),
            _bin(p.uuid),
            _bin(p.parent_uuid),
            _bin(AUTHOR_PERSON_UUID),
            _REASON_ORG_CHART,
        )
        for p in roster
        if p.parent_uuid
    ]
    cur.executemany(sql, rows)
    return cur.rowcount


def role_grants(
    tenant_uuid: str,
    roster: Iterable[Person],
    role_ids: dict[str, bytes],
) -> list[tuple[bytes, bytes, bytes, bytes, bytes, str]]:
    """The `person_roles` rows of the roster: admin and owner for the operator.

    The primary keys derive from the person, so `INSERT IGNORE` absorbs a repeat.
    """
    return [
        (
            _bin(str(uuid_mod.uuid5(uuid_mod.NAMESPACE_OID, f"{key_prefix}:{p.uuid}"))),
            _bin(tenant_uuid),
            _bin(p.uuid),
            role_ids[role],
            _bin(AUTHOR_PERSON_UUID),
            _REASON_ADMIN,
        )
        for p in roster
        if p.role == "admin"
        for role, key_prefix in (
            (ADMIN_ROLE_NAME, "person_role"),
            (OWNER_ROLE_NAME, "person_role:owner"),
        )
    ]


def seed_person_roles(
    cur: pymysql.cursors.Cursor,
    tenant_uuid: str,
    roster: Iterable[Person],
) -> int:
    """Grant `admin` and `owner` to every roster person whose role is `admin`.

    This — not a realm role — is what admits a caller to the admin-gated
    identity API. `require_admin` resolves the caller from the gateway JWT and
    looks for an active row here; it never reads `insight-admin` from the token.
    Without this step the whole admin surface answers 403 to everybody, the CEO
    included.

    The `roles` rows are created by the identity-resolution migrations, so they
    are looked up by name rather than inserted: a missing one means the
    migrations have not run, and failing loudly beats seeding a dangling grant.
    """
    names = (ADMIN_ROLE_NAME, OWNER_ROLE_NAME)
    cur.execute(
        "SELECT name, role_id FROM roles WHERE insight_tenant_id IS NULL AND name IN (%s, %s)",
        names,
    )
    role_ids = dict(cur.fetchall())
    missing = [name for name in names if name not in role_ids]
    if missing:
        raise RuntimeError(
            f"no {missing} row in identity.roles — the "
            "identity-resolution migrations have not been applied to this stand"
        )

    sql = """
        INSERT IGNORE INTO person_roles (
            person_role_id, insight_tenant_id, person_id, role_id,
            valid_from, valid_to, author_person_id, reason
        ) VALUES (
            %s, %s, %s, %s, '2000-01-01 00:00:00', NULL, %s, %s
        )
    """
    rows = role_grants(tenant_uuid, roster, role_ids)
    if not rows:
        return 0
    cur.executemany(sql, rows)
    return cur.rowcount


def run() -> None:
    logging.basicConfig(
        level=logging.INFO,
        format="%(asctime)s %(levelname)s %(name)s %(message)s",
    )

    tenant = config.parse_tenant_id(os.environ)
    dev_email = get_dev_user_email()
    roster = build_seeded_roster(dev_email, config.parse_org_headcount(os.environ))
    LOG.info(
        "seeding %d persons under tenant %s (dev lead = %s)",
        len(roster),
        tenant,
        dev_email,
    )

    # INVARIANT: `manifest.py` reads the same switch. A stand seeded without it
    # advertises no second tenant, and the tests that need one skip.
    cross_tenant = config.cross_tenant_fixture_enabled(os.environ)
    other_roster = build_other_tenant_roster() if cross_tenant else []
    twins = build_twin_roster(roster) if cross_tenant else []
    leads = build_lead_tenant_roster() if cross_tenant else []
    operators = build_lead_tenant_operator_roster() if cross_tenant else []
    if cross_tenant:
        LOG.info(
            "seeding %d caller(s) and %d twin(s) under tenant %s (cross-tenant fixture)",
            len(other_roster),
            len(twins),
            TENANT_OTHER,
        )
    else:
        LOG.info("cross-tenant fixture disabled (%s)", config.CROSS_TENANT_FIXTURE_ENV)

    with _connect() as conn:
        cur = conn.cursor()
        n_persons = seed_persons(cur, tenant, roster)
        n_login_id = seed_login_ids(cur, tenant, roster)
        n_names = seed_person_names(cur, tenant, roster)
        n_people = seed_people(cur, tenant, roster)
        n_org = seed_org_chart(cur, tenant, roster)
        n_roles = seed_person_roles(cur, tenant, roster)

        # INVARIANT: no person_roles in the second tenant. A role would make a
        # cross-tenant refusal ambiguous: the tenant or the grant?
        if other_roster:
            n_persons += seed_persons(cur, TENANT_OTHER, other_roster)
            n_login_id += seed_login_ids(cur, TENANT_OTHER, other_roster)
            n_names += seed_person_names(cur, TENANT_OTHER, other_roster)
            n_people += seed_people(cur, TENANT_OTHER, other_roster)

        # Twins do not sign in, so they get no login rows.
        if twins:
            n_persons += seed_persons(cur, TENANT_OTHER, twins, observed_at=TWIN_EMAIL_OBSERVED_AT)
            n_names += seed_person_names(cur, TENANT_OTHER, twins)
            n_people += seed_people(cur, TENANT_OTHER, twins)
            n_org += seed_org_chart(cur, TENANT_OTHER, twins)

        # A lead tenant's lead signs in and gets no role, like the second tenant's callers.
        for lead_tenant, lead in leads:
            n_persons += seed_persons(cur, lead_tenant, [lead])
            n_login_id += seed_login_ids(cur, lead_tenant, [lead])
            n_names += seed_person_names(cur, lead_tenant, [lead])
            n_people += seed_people(cur, lead_tenant, [lead])

        # Its operator holds the `admin` grant of its own tenant and nothing else.
        for lead_tenant, operator in operators:
            n_persons += seed_persons(cur, lead_tenant, [operator])
            n_login_id += seed_login_ids(cur, lead_tenant, [operator])
            n_names += seed_person_names(cur, lead_tenant, [operator])
            n_people += seed_people(cur, lead_tenant, [operator])
            n_roles += seed_person_roles(cur, lead_tenant, [operator])

    LOG.info(
        "DONE: persons=%d (new), login_id=%d (new), names=%d (new), people=%d (new), "
        "org_chart=%d (new), person_roles=%d (new)",
        n_persons,
        n_login_id,
        n_names,
        n_people,
        n_org,
        n_roles,
    )


if __name__ == "__main__":
    run()
