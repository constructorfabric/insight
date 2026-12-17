"""Bind the demo source accounts to the demo people who own them.

The seeder writes each person's email under its own `dev-seed` source, and the
bronze generators write source accounts that carry the same email. The
persons-seed links an unbound account only to a person whose bound accounts
carry its address, so a `dev-seed` email row claims nothing. Without these
bindings it mints a second person for every demo address.

A binding is a `value_type='id'` row under the account's source. The
persons-seed then reuses the binding and appends its observations to the seeded
person.
"""

from __future__ import annotations

import logging
import uuid as uuid_mod
from collections.abc import Iterable
from dataclasses import dataclass

import clickhouse_connect.driver.client
import pymysql

from . import config
from .identity import REASON_ROSTER
from .profiles import AUTHOR_PERSON_UUID, DEV_SEED_SOURCE_TYPE

LOG = logging.getLogger("seed.account_bindings")

REASON_ACCOUNT = f"{config.SEED_REASON_PREFIX}demo account"


@dataclass(frozen=True)
class SeededPerson:
    tenant: uuid_mod.UUID
    email: str
    person_id: uuid_mod.UUID


@dataclass(frozen=True)
class DemoAccount:
    tenant: uuid_mod.UUID
    source_type: str
    source_id: uuid_mod.UUID
    account_id: str
    email: str


@dataclass(frozen=True)
class AccountBinding:
    account: DemoAccount
    person_id: uuid_mod.UUID


def _address(email: str) -> str:
    # INVARIANT: the persons-seed's `casefold_email` lowercases and does not trim.
    return email.lower()


def bindings_for(
    accounts: Iterable[DemoAccount], persons: Iterable[SeededPerson]
) -> list[AccountBinding]:
    """One binding per account whose addresses name exactly one seeded person of its tenant.

    An account with an address held by two persons, or with addresses of two persons, gets none.
    """
    owners: dict[tuple[uuid_mod.UUID, str], set[uuid_mod.UUID]] = {}
    for person in persons:
        owners.setdefault((person.tenant, _address(person.email)), set()).add(person.person_id)

    first_row: dict[tuple[uuid_mod.UUID, str, uuid_mod.UUID, str], DemoAccount] = {}
    candidates: dict[tuple[uuid_mod.UUID, str, uuid_mod.UUID, str], set[uuid_mod.UUID]] = {}
    contested: set[tuple[uuid_mod.UUID, str, uuid_mod.UUID, str]] = set()
    for account in accounts:
        key = (account.tenant, account.source_type, account.source_id, account.account_id)
        first_row.setdefault(key, account)
        holders = owners.get((account.tenant, _address(account.email)), set())
        if len(holders) > 1:
            contested.add(key)
        candidates.setdefault(key, set()).update(holders)

    return [
        AccountBinding(first_row[key], next(iter(persons_of_account)))
        for key, persons_of_account in candidates.items()
        if len(persons_of_account) == 1 and key not in contested
    ]


class NoAccountBoundError(RuntimeError):
    """Seeded persons exist, but no demo account carries the address of one."""


_SEEDED_PERSONS_SQL = """
    SELECT insight_tenant_id, value_id, person_id
    FROM persons
    WHERE insight_source_type = %s
      AND value_type = 'email'
      AND reason = %s
      AND value_id IS NOT NULL
"""

_DEMO_ACCOUNTS_SQL = """
    SELECT DISTINCT
        toString(insight_tenant_id),
        insight_source_type,
        toString(insight_source_id),
        source_account_id,
        value
    FROM identity.identity_inputs
    WHERE value_type = 'email'
      AND operation_type = 'UPSERT'
      AND source_account_id IS NOT NULL
      AND value IS NOT NULL
      AND value != ''
"""

_BINDING_EXISTS_SQL = """
    SELECT 1 FROM persons
    WHERE insight_tenant_id = %s
      AND person_id = %s
      AND insight_source_type = %s
      AND insight_source_id = %s
      AND value_type = 'id'
      AND value_id = %s
    LIMIT 1
"""

_INSERT_BINDING_SQL = """
    INSERT INTO persons (
        value_type, insight_source_type, insight_source_id,
        insight_tenant_id, value_id,
        person_id, author_person_id, reason
    ) VALUES (
        'id', %s, %s, %s, %s, %s, %s, %s
    )
"""


def read_seeded_persons(cur: pymysql.cursors.Cursor) -> list[SeededPerson]:
    cur.execute(_SEEDED_PERSONS_SQL, (DEV_SEED_SOURCE_TYPE, REASON_ROSTER))
    return [
        SeededPerson(
            tenant=uuid_mod.UUID(bytes=bytes(tenant)),
            email=str(email),
            person_id=uuid_mod.UUID(bytes=bytes(person)),
        )
        for tenant, email, person in cur.fetchall()
    ]


def read_demo_accounts(client: clickhouse_connect.driver.client.Client) -> list[DemoAccount]:
    result = client.query(_DEMO_ACCOUNTS_SQL)
    return [
        DemoAccount(
            tenant=uuid_mod.UUID(str(tenant)),
            source_type=str(source_type),
            source_id=uuid_mod.UUID(str(source_id)),
            account_id=str(account_id),
            email=str(email),
        )
        for tenant, source_type, source_id, account_id, email in result.result_rows
    ]


def write_bindings(cur: pymysql.cursors.Cursor, bindings: Iterable[AccountBinding]) -> int:
    """Insert the bindings not yet recorded. Checked explicitly: `created_at` is in the unique key."""
    inserted = 0
    for binding in bindings:
        account = binding.account
        cur.execute(
            _BINDING_EXISTS_SQL,
            (
                account.tenant.bytes,
                binding.person_id.bytes,
                account.source_type,
                account.source_id.bytes,
                account.account_id,
            ),
        )
        if cur.fetchone() is not None:
            continue

        cur.execute(
            _INSERT_BINDING_SQL,
            (
                account.source_type,
                account.source_id.bytes,
                account.tenant.bytes,
                account.account_id,
                binding.person_id.bytes,
                uuid_mod.UUID(AUTHOR_PERSON_UUID).bytes,
                REASON_ACCOUNT,
            ),
        )
        inserted += cur.rowcount
    return inserted


def run() -> None:
    from .identity import _connect
    from .silver import _ch_client

    client = _ch_client()
    try:
        accounts = read_demo_accounts(client)
    finally:
        client.close()

    with _connect() as conn:
        cur = conn.cursor()
        persons = read_seeded_persons(cur)
        bindings = bindings_for(accounts, persons)
        if persons and not bindings:
            raise NoAccountBoundError(
                f"{len(persons)} seeded person(s) and {len(accounts)} demo account(s) gave no "
                "binding. The persons-seed would create a second person for each demo address."
            )
        inserted = write_bindings(cur, bindings)

    LOG.info("DONE: %d demo account(s) bound to seeded persons (%d new)", len(bindings), inserted)
