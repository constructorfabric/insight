"""Lead tenants: one lead each, so a data-path module reads under a tenant of its own."""

from __future__ import annotations

import json
import pathlib
import re

import pytest

from insight_seed import config, manifest, profiles
from insight_seed.keycloak_realm import build_realm

_EMAIL = "dev.lead@example.com"
_TENANT = "3f1d8f4e-6c2a-4a9b-91d7-8e5c0b2a7f36"


def _env(cross_tenant: str) -> dict[str, str]:
    return {
        "DEV_USER_EMAIL": _EMAIL,
        config.TENANT_ENV: _TENANT,
        "SEED_ANCHOR_DATE": "2026-06-30",
        "SEED_DAYS": "60",
        config.CROSS_TENANT_FIXTURE_ENV: cross_tenant,
    }


def test_every_lead_tenant_is_its_own_with_its_own_lead() -> None:
    leads = profiles.build_lead_tenant_roster()
    tenants = [tenant for tenant, _ in leads]
    people = [person for _, person in leads]

    assert len(leads) == profiles.LEAD_TENANT_COUNT
    assert len(set(tenants)) == len(tenants)
    assert not {_TENANT, profiles.TENANT_DEFAULT, profiles.TENANT_OTHER} & set(tenants)
    assert len({p.uuid for p in people}) == len({p.email for p in people}) == len(people)
    roster = profiles.build_roster(_EMAIL) + profiles.build_other_tenant_roster()
    assert not {p.uuid for p in people} & {p.uuid for p in roster}
    assert not {p.email for p in people} & {p.email for p in roster}
    for person in people:
        assert (person.role, person.team, person.parent_uuid) == ("lead", None, None), person


def test_the_realm_signs_each_lead_in_under_its_own_tenant() -> None:
    realm = build_realm(_EMAIL, _TENANT, [], "example-secret", 0)
    users = {user["id"]: user for user in realm["users"]}

    for tenant, lead in profiles.build_lead_tenant_roster():
        user = users[lead.uuid]
        assert user["attributes"]["tenant_id"] == [tenant], lead.email
        assert user["realmRoles"] == ["insight-lead"], lead.email


def test_the_manifest_names_each_lead_by_fixture_only_with_the_fixture() -> None:
    doc = manifest.build_manifest(_env("1"))
    leads = doc["tenants"]["leads"]
    personas = {p["uuid"] for p in doc["personas"]}

    assert leads == {
        profiles.lead_tenant_fixture(index): tenant
        for index, (tenant, _) in enumerate(profiles.build_lead_tenant_roster(), start=1)
    }
    for name in leads:
        assert doc["fixtures"][name]["uuid"] in personas, name
    assert manifest.build_manifest(_env("0"))["tenants"]["leads"] == {}


def _compose_local_login() -> dict[str, object]:
    compose = next(
        (
            parent / "docker-compose.yml"
            for parent in pathlib.Path(__file__).resolve().parents
            if (parent / "docker-compose.yml").is_file()
        ),
        None,
    )
    if compose is None:
        pytest.skip("docker-compose.yml is not in this tree")
    lines = compose.read_text().splitlines()
    start = next(i for i, line in enumerate(lines) if "idp__local_login:" in line)
    indent = len(lines[start]) - len(lines[start].lstrip())
    block = []
    for line in lines[start + 1 :]:
        if line.strip() and len(line) - len(line.lstrip()) <= indent:
            break
        block.append(line.strip())
    # Compose fills `${NAME:-default}` from the env; the defaults are what a test stand runs.
    text = re.sub(r"\$\{[A-Z_]+:-([^}]*)\}", r"\1", " ".join(block))
    loaded: dict[str, object] = json.loads(text)
    return loaded


def test_the_compose_authenticator_admits_every_realm_tenant() -> None:
    mapped = set(_compose_local_login())
    tenants = {profiles.TENANT_DEFAULT, profiles.TENANT_OTHER}
    tenants |= {tenant for tenant, _ in profiles.build_lead_tenant_roster()}
    assert mapped == tenants
