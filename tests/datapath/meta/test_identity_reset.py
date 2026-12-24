"""A reused tenant forgets what earlier specs left in identity, and keeps the seed."""

from __future__ import annotations

import ast
import uuid
from collections.abc import Iterator
from pathlib import Path

import pytest
from insight_datapath import mariadb
from insight_datapath.identity_journal import IDENTITY_DATABASE
from insight_datapath.identity_reset import SEED_REASON_PREFIX, forget_spec_identity
from insight_datapath.instance import InstanceConfig

REPO_ROOT = Path(__file__).resolve().parents[3]
SEED_CONFIG = REPO_ROOT / "src/ingestion/tools/seed/insight_seed/config.py"

REUSED = "0e5e7000-0000-4000-8000-000000000001"
OTHER = "0e5e7000-0000-4000-8000-000000000002"
SOURCE = "00000000-0000-4000-8000-00000000f0e7"
SEEDED = str(uuid.UUID(int=0x5EED))
MINTED = str(uuid.UUID(int=0x5BEC))
SEEDED_REASON = f"{SEED_REASON_PREFIX}demo roster"


def test_the_seed_prefix_is_the_one_the_seed_writes() -> None:
    """Copied rather than imported: the seeder is not a dependency of this project."""
    tree = ast.parse(SEED_CONFIG.read_text(encoding="utf-8"))
    values = [
        ast.literal_eval(node.value)
        for node in ast.walk(tree)
        if isinstance(node, ast.Assign)
        and any(getattr(target, "id", "") == "SEED_REASON_PREFIX" for target in node.targets)
    ]
    assert values == [SEED_REASON_PREFIX], f"{SEED_CONFIG}: SEED_REASON_PREFIX is {values}"


def _execute(cfg: InstanceConfig, sql: str, parameters: tuple[object, ...]) -> None:
    mariadb.query(cfg, sql, parameters, database=IDENTITY_DATABASE)


def _person(
    cfg: InstanceConfig, tenant: str, person: str, account: str, reason: str | None
) -> None:
    _execute(
        cfg,
        "INSERT INTO persons (value_type, insight_source_type, insight_source_id, "
        "insight_tenant_id, value_id, person_id, author_person_id, reason) VALUES "
        "('id', 'github', UNHEX(REPLACE(%s, '-', '')), UNHEX(REPLACE(%s, '-', '')), %s, "
        "UNHEX(REPLACE(%s, '-', '')), UNHEX(REPLACE(%s, '-', '')), %s)",
        (SOURCE, tenant, account, person, person, reason),
    )
    _execute(
        cfg,
        "INSERT IGNORE INTO people (insight_tenant_id, person_id, email, attributes, valid_from) "
        "VALUES (UNHEX(REPLACE(%s, '-', '')), UNHEX(REPLACE(%s, '-', '')), %s, JSON_OBJECT(), "
        "'2000-01-01 00:00:00')",
        (tenant, person, f"{account}@example.com"),
    )


def _rows(cfg: InstanceConfig, tenant: str) -> dict[str, set[tuple[str, str]]]:
    persons = mariadb.query(
        cfg,
        "SELECT LOWER(HEX(person_id)), value_id FROM persons "
        "WHERE insight_tenant_id = UNHEX(REPLACE(%s, '-', ''))",
        (tenant,),
        database=IDENTITY_DATABASE,
    )
    people = mariadb.query(
        cfg,
        "SELECT LOWER(HEX(person_id)), email FROM people "
        "WHERE insight_tenant_id = UNHEX(REPLACE(%s, '-', ''))",
        (tenant,),
        database=IDENTITY_DATABASE,
    )
    operations = mariadb.query(
        cfg,
        "SELECT operation_type, status FROM operations "
        "WHERE insight_tenant_id = UNHEX(REPLACE(%s, '-', ''))",
        (tenant,),
        database=IDENTITY_DATABASE,
    )
    return {
        "persons": {(str(uuid.UUID(hex=p)), str(v)) for p, v in persons},
        "people": {(str(uuid.UUID(hex=p)), str(e)) for p, e in people},
        "operations": {(str(t), str(s)) for t, s in operations},
    }


@pytest.fixture
def reused_tenant(instance_cfg: InstanceConfig) -> Iterator[None]:
    """A seeded lead, a binding a spec added to it, and a person a spec minted."""
    for tenant in (REUSED, OTHER):
        _person(instance_cfg, tenant, SEEDED, "lead", SEEDED_REASON)
        _person(instance_cfg, tenant, SEEDED, "lead-alias", "datapath spec binding")
        _person(instance_cfg, tenant, MINTED, "minted", None)
        _execute(
            instance_cfg,
            "INSERT INTO operations (operation_id, operation_type, status, insight_tenant_id, "
            "author_person_id) VALUES (UNHEX(REPLACE(UUID(), '-', '')), 'seed', 'completed', "
            "UNHEX(REPLACE(%s, '-', '')), UNHEX(REPLACE(%s, '-', '')))",
            (tenant, SEEDED),
        )
    yield
    for table in ("persons", "people", "operations"):
        _execute(
            instance_cfg,
            f"DELETE FROM {table} WHERE insight_tenant_id IN "
            "(UNHEX(REPLACE(%s, '-', '')), UNHEX(REPLACE(%s, '-', '')))",
            (REUSED, OTHER),
        )


@pytest.mark.usefixtures("reused_tenant")
def test_a_reused_tenant_keeps_only_its_seed(instance_cfg: InstanceConfig) -> None:
    before_other = _rows(instance_cfg, OTHER)

    deleted = forget_spec_identity(instance_cfg, [REUSED])

    assert _rows(instance_cfg, REUSED) == {
        "persons": {(SEEDED, "lead")},
        "people": {(SEEDED, "lead@example.com")},
        "operations": set(),
    }
    assert deleted == {REUSED: 4}, deleted
    assert _rows(instance_cfg, OTHER) == before_other, "a tenant not named keeps every row"
