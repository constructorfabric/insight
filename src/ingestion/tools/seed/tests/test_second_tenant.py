"""The second tenant: twins that share emails and sources with demo persons."""

from __future__ import annotations

from types import SimpleNamespace

import pytest

from insight_seed import config, identity, manifest, preflight, profiles, silver
from insight_seed.generators import insert
from insight_seed.generators.insert import RESET_TARGETS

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


def test_a_twin_shares_everything_with_its_original_but_the_person_id() -> None:
    roster = profiles.build_roster(_EMAIL)
    originals = {p.uuid: p for p in profiles.twinned_persons(roster)}

    for twin in profiles.build_twin_roster(roster):
        original = next(p for p in originals.values() if profiles.twin_uuid(p.uuid) == twin.uuid)
        assert (twin.email, twin.team, twin.role) == (
            original.email,
            original.team,
            original.role,
        ), f"twin of {original.email} drifted"
        assert twin.uuid not in {p.uuid for p in roster}, f"twin of {original.email} reuses an ID"


def test_twins_cover_every_team_and_all_report_up_to_the_reader() -> None:
    roster = profiles.build_roster(_EMAIL)
    twins = profiles.build_twin_roster(roster)
    twin_ids = {t.uuid for t in twins}

    teams = {p.team for p in roster if p.team is not None}
    assert {t.team for t in twins if t.role == "lead"} == teams
    assert {t.team for t in twins if t.role == "ic"} == teams
    for twin in twins:
        assert twin.parent_uuid in twin_ids | {profiles.OTHER_TENANT_READER_UUID}, twin
    assert {t.role for t in twins if t.parent_uuid == profiles.OTHER_TENANT_READER_UUID} == {"lead"}


@pytest.mark.parametrize(
    ("cross_tenant", "expected"),
    [("1", (_TENANT, profiles.TENANT_OTHER)), ("0", (_TENANT,))],
)
def test_the_seed_writes_the_second_tenant_only_when_asked(
    cross_tenant: str, expected: tuple[str, ...]
) -> None:
    assert profiles.activity_tenants(_env(cross_tenant)) == expected


def test_rows_of_the_second_tenant_are_not_foreign_to_a_re_seed() -> None:
    """The guard lists every seeded tenant, so a re-seed does not refuse its own twins."""

    class _Client:
        def __init__(self) -> None:
            self.parameters: list[dict[str, object]] = []

        def query(self, sql: str, parameters: dict[str, object] | None = None) -> object:
            if "system.columns" in sql:
                return SimpleNamespace(
                    result_rows=[("silver", "class_people", "insight_tenant_id")]
                )
            self.parameters.append(parameters or {})
            return SimpleNamespace(result_rows=[])

    client = _Client()
    preflight._foreign_silver_rows(client, profiles.activity_tenants(_env("1")))

    assert client.parameters == [{"tenants": [_TENANT, profiles.TENANT_OTHER]}]


class _TruncateClient:
    def __init__(self) -> None:
        self.commands: list[str] = []

    def query(self, sql: str, parameters: dict[str, str] | None = None) -> object:
        del sql, parameters
        return SimpleNamespace(result_rows=[("ReplacingMergeTree",)])

    def command(self, sql: str) -> None:
        self.commands.append(sql)


def test_keep_existing_rows_stops_the_reset_only_inside_its_block() -> None:
    client = _TruncateClient()

    with insert.keep_existing_rows():
        insert.truncate(client, *RESET_TARGETS[0])  # type: ignore[arg-type]
    assert client.commands == [], "the second tenant's pass cleared the first tenant's rows"

    insert.truncate(client, *RESET_TARGETS[0])  # type: ignore[arg-type]
    assert len(client.commands) == 1, "the reset stayed off after the block"


def test_the_second_tenant_is_generated_after_the_stand_tenant_and_keeps_its_rows(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    for key, value in _env("1").items():
        monkeypatch.setenv(key, value)
    calls: list[tuple[str, frozenset[str], bool]] = []

    def record(
        client: object, roster: list[profiles.Person], tenant: str, days: int
    ) -> dict[str, int]:
        del client, days
        kept = insert._KEEP_EXISTING_ROWS.get()
        calls.append((tenant, frozenset(p.uuid for p in roster), kept))
        return {}

    monkeypatch.setattr(silver, "_generate_tenant_rows", record)

    silver.generate_rows(object())  # type: ignore[arg-type]

    roster = profiles.build_roster(_EMAIL)
    other_org = frozenset(p.uuid for p in profiles.build_other_tenant_org(roster))
    assert [(tenant, kept) for tenant, _, kept in calls] == [
        (_TENANT, False),
        (profiles.TENANT_OTHER, True),
    ]
    assert calls[1][1] == other_org
    assert profiles.OTHER_TENANT_READER_UUID in other_org, (
        "no employee for the twin leads to report to"
    )


def test_the_manifest_names_the_twin_of_each_twinned_fixture() -> None:
    doc = manifest.build_manifest(_env("1"))
    twins = doc["tenants"]["twins"]
    fixtures = doc["fixtures"]

    assert {"dev_lead", "development_ic", "sales_ic"} <= set(twins)
    for name, twin_id in twins.items():
        assert twin_id == profiles.twin_uuid(fixtures[name]["uuid"]), name
        assert twin_id not in {p["uuid"] for p in doc["personas"]}, (
            f"twin of {name} is a persona: twins do not sign in"
        )


def test_without_the_second_tenant_the_manifest_names_no_other_tenant_and_no_twin() -> None:
    tenants = manifest.build_manifest(_env("0"))["tenants"]
    assert (tenants["other"], tenants["twins"]) == (None, {})


def test_the_manifest_names_exactly_the_tenants_the_seed_writes() -> None:
    for flag in ("1", "0"):
        tenants = manifest.build_manifest(_env(flag))["tenants"]
        named = tuple(t for t in (tenants["default"], tenants["other"]) if t)
        assert named == profiles.activity_tenants(_env(flag)), flag


class _InsertCursor:
    def __init__(self) -> None:
        self.created_at: list[object] = []
        self.rowcount = 0

    def execute(self, sql: str, params: tuple[object, ...] = ()) -> None:
        if sql.strip().upper().startswith("INSERT"):
            self.created_at.append(params[-1])
            self.rowcount = 1

    def fetchone(self) -> None:
        return None


def test_a_twin_email_is_observed_after_every_other_observation_of_it() -> None:
    """#4485: a cross-tenant "latest person for an email" must pick the twin on every run."""
    twins = profiles.build_twin_roster(profiles.build_roster(_EMAIL))
    cur = _InsertCursor()

    identity.seed_persons(
        cur,  # type: ignore[arg-type]
        profiles.TENANT_OTHER,
        twins,
        observed_at=profiles.TWIN_EMAIL_OBSERVED_AT,
    )
    identity.seed_persons(cur, _TENANT, profiles.build_roster(_EMAIL))  # type: ignore[arg-type]

    naive_utc = profiles.TWIN_EMAIL_OBSERVED_AT.replace(tzinfo=None)
    assert cur.created_at[: len(twins)] == [naive_utc] * len(twins)
    assert set(cur.created_at[len(twins) :]) == {None}, "the stand tenant keeps the column default"
    assert profiles.TWIN_EMAIL_OBSERVED_AT.year >= 2099
