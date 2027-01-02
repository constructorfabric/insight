"""One spec's data path on an instance, from seeded bronze to a caller that reads it.

The sequence mirrors the pipeline a connector drives in production: seed the spec's
bronze, build the staging models that read it, build the silver classes above them,
let the product mint the spec's people and publish them, then build gold and ask for
the metric as a seeded persona.

The identity inputs are rebuilt from scratch each time: the model admits only rows
above the version it already holds, and a stand's own seed has raised that past
anything a spec writes, so an incremental build would leave the previous spec's
people in place and mint against those.

A spec addresses people by email. The wire carries person ids, so requests translate
on the way out and responses on the way back, and a test asserts in the spec's terms.

A spec may also seed a neighbour: another tenant's world in the same warehouse, built
and minted beside its own, which no read of this tenant may ever see.

Specs that each own a tenant share one build: every spec seeds under its tenant, one
dbt pass builds them all, and each reads through its own tenant's caller.
"""

from __future__ import annotations

import logging
import re
from dataclasses import dataclass, field
from typing import Any

from insight_datapath.bindings import Bindings
from insight_datapath.caller import StandCaller
from insight_datapath.ch_seeder import CHSeeder
from insight_datapath.dbt_runner import DbtRunner
from insight_datapath.fixture_loader import IdentityAccount, TestYaml
from insight_datapath.identity_reset import forget_spec_identity
from insight_datapath.metric_expect import Ledger, MetricResponse
from insight_datapath.reset import clear
from insight_datapath.subjects import SubjectError, Subjects
from insight_datapath.tracked_models import TrackedModels

LOG = logging.getLogger("datapath.spec")

_EMAIL_TOKEN = re.compile(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}")

#: These models' own dbt tests assert a completeness one spec's seed cannot satisfy.
_RUN_WITHOUT_TESTS = frozenset({"class_hr_working_hours"})


def all_persona_emails(
    bronze: dict[str, list[dict[str, Any]]], *, excluding: str = ""
) -> list[str]:
    """Every address of the spec's own cast.

    All of them, not only the ones a test requests: a peer pool is built from cohort
    members that are seeded as data and never asked for by name. `excluding` drops
    the caller, who appears in the spec's rows as the supervisor its people report to
    but belongs to the instance rather than to the spec.
    """
    found: set[str] = set()

    def walk(value: Any) -> None:
        if isinstance(value, str):
            found.update(token.lower() for token in _EMAIL_TOKEN.findall(value))
        elif isinstance(value, dict):
            for item in value.values():
                walk(item)
        elif isinstance(value, list):
            for item in value:
                walk(item)

    walk(bronze)
    return sorted(found - {excluding.strip().lower()})


_HR_RECORDS = "bronze_bamboohr.employees"

#: The tenant a module's neighbour is seeded under; never an instance's own.
NEIGHBOUR_TENANT = "5d2c8e1a-3b7f-4c9d-a6e0-2f4b8c1d7e93"


def declared_people(bronze: dict[str, list[dict[str, Any]]], *, excluding: str = "") -> set[str]:
    """The addresses the spec seeds an employment record for.

    Seeding one is how a spec says "this is a person"; every other address in its
    bronze is activity data, and the product is right to leave an account whose
    owner it was never told about unresolved.
    """
    rows = bronze.get(_HR_RECORDS) or []
    found = {
        str(row["workEmail"]).strip().lower()
        for row in rows
        if isinstance(row, dict) and row.get("workEmail")
    }
    return found - {excluding.strip().lower()}


def translate(value: Any, mapping: dict[str, str]) -> Any:
    """Deep-copy `value`, swapping every mapped string."""
    if isinstance(value, str):
        return mapping.get(value, mapping.get(value.strip().lower(), value))
    if isinstance(value, list):
        return [translate(item, mapping) for item in value]
    if isinstance(value, dict):
        return {key: translate(item, mapping) for key, item in value.items()}
    return value


def canonical_emails(person_ids: dict[str, str], of_record: dict[str, str]) -> dict[str, str]:
    """One address per person for reading a response back in the spec's terms.

    Several of a person's addresses can resolve to them once their accounts are
    bound together, and a response names the person once. The address on their
    employment record is the one a spec calls them by, so it wins; anything else
    resolves to whichever address the map happened to answer first.
    """
    by_person = {person_id: email for email, person_id in person_ids.items()}
    by_person.update({person_id: email for email, person_id in of_record.items()})
    return by_person


@dataclass(frozen=True)
class Neighbour:
    """Another tenant's spec, seeded and minted beside the one under test."""

    spec: TestYaml
    subjects: Subjects


def keyed_under(
    bronze: dict[str, list[dict[str, Any]]], tenant: str
) -> dict[str, list[dict[str, Any]]]:
    """`bronze` with every row key led by `tenant`, as each tenant's connector writes it.

    Two tenants reporting one source id must never write one row: a neighbour seeded
    under the spec's own keys would replace the spec's rows instead of standing beside
    them. A key the spec already builds from its tenant leads with it and is kept.
    """
    return {table: [_keyed_row(row, tenant) for row in rows] for table, rows in bronze.items()}


def _keyed_row(row: dict[str, Any], tenant: str) -> dict[str, Any]:
    key = row.get("unique_key")
    if not key or str(key).startswith(tenant):
        return row
    return {**row, "unique_key": f"{tenant}-{key}"}


@dataclass
class SpecRun:
    """A spec's built data path and the caller that reads it."""

    spec: TestYaml
    caller: StandCaller
    tenant: str
    to_person_id: dict[str, str]
    to_email: dict[str, str]
    ledger: Ledger
    bindings: Bindings | None
    _test_name: str = ""
    _open: list[MetricResponse] = field(default_factory=list)

    def begin(self, test_name: str) -> None:
        self._test_name = test_name
        self._open = []

    def call(self, request: dict[str, Any]) -> MetricResponse:
        """Send `request` as the spec wrote it; the response reads in the spec's emails."""
        self.ledger.record_request(request.get("body") or {})
        status, payload = self.caller.call_request(translate(request, self.to_person_id))
        if status != 200:
            LOG.warning("HTTP %d; body: %r", status, payload)
        response = MetricResponse(
            status, translate(payload, self.to_email), test_name=self._test_name, ledger=self.ledger
        )
        self._open.append(response)
        return response

    def bind(self, account: IdentityAccount) -> None:
        """Apply one operator decision after gold is built, as a correction lands in production."""
        self._bindings().apply([account], {}, self.to_person_id)

    def detach(self, account: IdentityAccount) -> None:
        """Move the account to a person of its own, undoing whatever this or an earlier run bound."""
        self._bindings().detach(account)

    def _bindings(self) -> Bindings:
        if self.bindings is None:
            raise RuntimeError(
                f"{self.spec.name}: this run cannot bind or detach: no operator of tenant "
                f"{self.tenant} is known"
            )
        return self.bindings

    def end(self) -> None:
        """Every row the test selected must have its view's required fields asserted."""
        opened, self._open = self._open, []
        for response in opened:
            response.check_complete()


def run_spec(
    spec: TestYaml,
    *,
    ch_seeder: CHSeeder,
    dbt_runner: DbtRunner,
    subjects: Subjects,
    caller: StandCaller,
    caller_email: str,
    tenant: str,
    bindings: Bindings,
    ledger: Ledger,
    neighbour: Neighbour | None = None,
) -> SpecRun:
    """Seed, build and publish one spec; returns the caller its tests read through."""
    tracked = TrackedModels(dbt_runner, ch_seeder)
    clear(ch_seeder.cfg, ch_seeder.ledger.drain())
    ch_seeder.seed_bronze(spec.bronze, spec.schemas)
    touched = set(spec.touched_tables)
    if neighbour is not None:
        neighbour_bronze = keyed_under(neighbour.spec.bronze, neighbour.subjects.tenant_id)
        ch_seeder.seed_bronze(neighbour_bronze, neighbour.spec.schemas)
        touched |= set(neighbour.spec.touched_tables)

    _build_identity_inputs(dbt_runner, tracked, touched)
    cast = declared_people(spec.bronze, excluding=caller_email)
    if cast:
        subjects.publish()
    if neighbour is not None and declared_people(neighbour.spec.bronze, excluding=caller_email):
        neighbour.subjects.publish()
    person_ids, of_record = _resolve(spec, subjects, cast, caller_email)

    bindings.apply(spec.identity_accounts, spec.identity_aliases, person_ids)

    _build_gold(dbt_runner)

    return SpecRun(
        spec=spec,
        caller=caller,
        tenant=tenant,
        to_person_id=person_ids,
        to_email=canonical_emails(person_ids, of_record),
        ledger=ledger,
        bindings=bindings,
    )


@dataclass(frozen=True)
class OwnTenant:
    """A spec seeded under a tenant of its own, and the caller who reads it there."""

    spec: TestYaml
    subjects: Subjects
    caller: StandCaller
    caller_email: str
    bindings: Bindings | None = None


def run_own_tenants(
    members: list[OwnTenant],
    *,
    ch_seeder: CHSeeder,
    dbt_runner: DbtRunner,
    ledger: Ledger,
) -> list[SpecRun]:
    """Seed every spec under its own tenant, build them all once, and read each apart.

    A binding is an operator decision in one tenant. A member binds through the
    operator of its own tenant; a member without one is refused if it carries bindings.
    A tenant forgets the identity rows earlier specs left, so a reused account starts unbound.
    """
    tenants = [member.subjects.tenant_id for member in members]
    if len(set(tenants)) != len(tenants):
        raise ValueError(f"own-tenant specs must not share a tenant: {tenants}")
    for member in members:
        _refuse_a_foreign_operator(member)

    tracked = TrackedModels(dbt_runner, ch_seeder)
    clear(ch_seeder.cfg, ch_seeder.ledger.drain())
    forgotten = forget_spec_identity(ch_seeder.cfg, tenants)
    touched: set[tuple[str, str]] = set()
    for member in members:
        ch_seeder.seed_bronze(
            keyed_under(member.spec.bronze, member.subjects.tenant_id), member.spec.schemas
        )
        touched |= set(member.spec.touched_tables)

    _build_identity_inputs(dbt_runner, tracked, touched)
    resolved = []
    for member in members:
        cast = declared_people(member.spec.bronze, excluding=member.caller_email)
        if cast or forgotten[member.subjects.tenant_id]:
            member.subjects.publish()
        person_ids, of_record = _resolve(member.spec, member.subjects, cast, member.caller_email)
        if member.bindings is not None:
            member.bindings.apply(
                member.spec.identity_accounts, member.spec.identity_aliases, person_ids
            )
        resolved.append((person_ids, of_record))

    _build_gold(dbt_runner)

    return [
        SpecRun(
            spec=member.spec,
            caller=member.caller,
            tenant=member.subjects.tenant_id,
            to_person_id=person_ids,
            to_email=canonical_emails(person_ids, of_record),
            ledger=ledger,
            bindings=member.bindings,
        )
        for member, (person_ids, of_record) in zip(members, resolved, strict=True)
    ]


def _refuse_a_foreign_operator(member: OwnTenant) -> None:
    """A member binds only through the operator of its own tenant."""
    carries = bool(member.spec.identity_accounts or member.spec.identity_aliases)
    if member.bindings is None:
        if carries:
            raise ValueError(
                f"{member.spec.name}: an own-tenant spec with bindings needs the operator of "
                f"tenant {member.subjects.tenant_id}"
            )
        return
    if member.bindings.tenant != member.subjects.tenant_id:
        raise ValueError(
            f"{member.spec.name}: its operator acts in tenant {member.bindings.tenant}, "
            f"not in {member.subjects.tenant_id}"
        )


def _build_identity_inputs(
    dbt_runner: DbtRunner, tracked: TrackedModels, touched: set[tuple[str, str]]
) -> None:
    """Build the slice of staging and silver the seeded tables feed, then the identity inputs."""
    staging, silver = dbt_runner.derive_selectors(touched)
    tracked.build(staging, with_ancestors=True)

    silver_set = set(silver)
    tracked.build(sorted(silver_set - _RUN_WITHOUT_TESTS))
    tracked.run(sorted(silver_set & _RUN_WITHOUT_TESTS))
    if "class_collab_meeting_activity" in silver_set:
        tracked.run(["class_focus_metrics"], full_refresh=True)

    tracked.run(["identity_inputs"], full_refresh=True)


def _resolve(
    spec: TestYaml, subjects: Subjects, cast: set[str], caller_email: str
) -> tuple[dict[str, str], dict[str, str]]:
    """The person ids identity minted for the spec's people, and those of its records."""
    emails = all_persona_emails(spec.bronze, excluding=caller_email)
    of_record = subjects.person_ids_of_records(spec.bronze.get(_HR_RECORDS) or [])
    person_ids = {**subjects.person_ids(emails), **of_record}
    unresolved = sorted(cast - set(person_ids))
    if unresolved:
        raise SubjectError(
            f"{spec.name}: identity resolved no person for {', '.join(unresolved)}, "
            "though the spec seeds an employment record for each. Minting runs over the "
            "identity inputs those records feed, so an address with a record and no person "
            "means resolution declined it."
        )
    return person_ids, of_record


def _build_gold(dbt_runner: DbtRunner) -> None:
    dbt_runner.run("tag:identity:map")
    # `build`, not `run`: gold carries ~30 singular build-integrity tests plus
    # the schema generics, and no other pre-merge suite executes them — the
    # datapath specs are the only place gold is built over real data.
    dbt_runner.build("tag:gold")
