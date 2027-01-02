"""Prepare isolated scenario batches and enforce metric assertion completeness.

A spec module may also name another spec in `NEIGHBOUR`, seeded and minted under a
second tenant beside it, so the module's reads prove that tenant stays out of sight.

A module marked `own_tenant` seeds and reads under a lead tenant of its own. Up to one
module per lead tenant share one build, and each module's exact totals prove that no
other module's rows reach it.
"""

from __future__ import annotations

from collections.abc import Iterator
from pathlib import Path

import pytest
from insight_datapath.bindings import Bindings
from insight_datapath.caller import StandCaller
from insight_datapath.ch_seeder import CHSeeder
from insight_datapath.dbt_runner import DbtRunner
from insight_datapath.fixture_loader import TestYaml, load
from insight_datapath.instance import InstanceConfig
from insight_datapath.metric_definitions import collect
from insight_datapath.metric_expect import Ledger
from insight_datapath.shared_dataset import Scenario, combine, namespace
from insight_datapath.spec_runner import (
    NEIGHBOUR_TENANT,
    Neighbour,
    OwnTenant,
    SpecRun,
    run_own_tenants,
    run_spec,
)
from insight_datapath.subjects import Subjects
from insight_stand.manifest import Manifest
from insight_stand.personas import PersonaSession, open_session
from insight_stand.stand import artifact_dir, resolve_endpoint

METRICS_ROOT = Path(__file__).parent
REPO_ROOT = METRICS_ROOT.parents[2]

LEDGER = Ledger()
OWN_TENANT_MODULES = pytest.StashKey[list[Path]]()


def own_tenant_batch(config: pytest.Config, module_path: Path, size: int) -> int:
    """The batch of an own-tenant module: one module for each of the stand's `size` lead tenants."""
    return config.stash[OWN_TENANT_MODULES].index(module_path.resolve()) // size


@pytest.fixture(scope="session")
def shared_readers() -> dict[Path, SpecRun]:
    return {}


def pytest_collection_modifyitems(config: pytest.Config, items: list[pytest.Item]) -> None:
    if config.getoption("numprocesses", default=0):
        raise pytest.UsageError("Datapath tests require one pytest process per isolated stand")
    own_tenant_modules = sorted(
        {item.path.resolve() for item in items if item.get_closest_marker("own_tenant")}
    )
    config.stash[OWN_TENANT_MODULES] = own_tenant_modules
    # A module that clears the warehouse between two members of a batch would
    # erase the rows the later member reads, so the own-tenant modules run as one
    # block, in the order their batches take them.
    rank = {path: index for index, path in enumerate(own_tenant_modules)}
    items.sort(
        key=lambda item: (
            item.get_closest_marker("shared_dataset") is None,
            rank.get(item.path.resolve(), -1),
        )
    )


@pytest.fixture(scope="module")
def shared_batch(
    request: pytest.FixtureRequest,
    shared_readers: dict[Path, SpecRun],
    ch_seeder: CHSeeder,
    dbt_runner: DbtRunner,
    subjects: Subjects,
    caller: StandCaller,
    caller_session: PersonaSession,
    stand_manifest: Manifest,
    bindings: Bindings,
) -> dict[Path, SpecRun]:
    if shared_readers:
        return shared_readers
    scenarios: dict[Path, Scenario] = {}
    for item in request.session.items:
        if item.get_closest_marker("shared_dataset") is None:
            continue
        module = item.module
        path = Path(module.__file__).parent / f"{module.SPEC}.test.yaml"
        if path in scenarios:
            continue
        loaded = load(
            path,
            substitutions={
                "tenant": stand_manifest.tenant,
                "supervisor_email": caller_session.email,
                "supervisor_name": caller_session.person.display_name,
            },
        )
        if loaded.skip:
            continue
        scenarios[path] = namespace(
            loaded, key=path.relative_to(METRICS_ROOT).as_posix(), caller_email=caller_session.email
        )
    prepared = run_spec(
        combine(list(scenarios.values())),
        ch_seeder=ch_seeder,
        dbt_runner=dbt_runner,
        subjects=subjects,
        caller=caller,
        caller_email=caller_session.email,
        tenant=stand_manifest.tenant,
        bindings=bindings,
        ledger=LEDGER,
    )
    shared_readers.update({path: scenario.reader(prepared) for path, scenario in scenarios.items()})
    return shared_readers


@pytest.fixture(scope="session")
def own_tenant_readers() -> dict[int, dict[Path, SpecRun] | Exception]:
    return {}


@pytest.fixture(scope="module")
def own_tenant_runs(
    request: pytest.FixtureRequest,
    own_tenant_readers: dict[int, dict[Path, SpecRun] | Exception],
    ch_seeder: CHSeeder,
    dbt_runner: DbtRunner,
    subjects: Subjects,
    instance_cfg: InstanceConfig,
    stand_manifest: Manifest,
) -> dict[Path, SpecRun]:
    """Every module of this one's batch, each under a lead tenant of its own, built once.

    A batch that failed fails each later module at once, with no second build or login.
    """
    leads = sorted(stand_manifest.tenants.leads.items())
    if not leads:
        raise pytest.UsageError("own-tenant modules need a stand seeded with lead tenants")
    group = own_tenant_batch(request.config, request.node.path, len(leads))
    prepared = own_tenant_readers.get(group)
    if isinstance(prepared, Exception):
        pytest.fail(f"own-tenant batch {group} failed in an earlier module: {prepared!r}")
    if prepared is not None:
        return prepared
    own_tenant_readers.clear()
    paths: list[Path] = []
    for item in request.session.items:
        if not item.get_closest_marker("own_tenant"):
            continue
        if own_tenant_batch(request.config, item.path, len(leads)) != group:
            continue
        path = Path(item.module.__file__).parent / f"{item.module.SPEC}.test.yaml"
        if path not in paths:
            paths.append(path)
    try:
        members = _own_tenant_members(paths, leads, subjects, instance_cfg, stand_manifest)
        runs = run_own_tenants(members, ch_seeder=ch_seeder, dbt_runner=dbt_runner, ledger=LEDGER)
    except Exception as error:
        own_tenant_readers[group] = error
        raise
    readers = {run.spec.path: run for run in runs}
    own_tenant_readers[group] = readers
    return readers


def _own_tenant_members(
    paths: list[Path],
    leads: list[tuple[str, str]],
    subjects: Subjects,
    instance_cfg: InstanceConfig,
    stand_manifest: Manifest,
) -> list[OwnTenant]:
    """One member for each spec: its lead's caller, and its operator only if it binds."""
    base_url = resolve_endpoint().base_url
    members = []
    for path, (fixture, tenant) in zip(paths, leads[: len(paths)], strict=True):
        session = open_session(fixture, stand_manifest, base_url)
        loaded = load(
            path,
            substitutions={
                "tenant": tenant,
                "supervisor_email": session.email,
                "supervisor_name": session.person.display_name,
            },
        )
        if loaded.skip:
            continue
        members.append(
            OwnTenant(
                spec=loaded,
                subjects=subjects.for_tenant(tenant),
                caller=StandCaller(session.client),
                caller_email=session.email,
                bindings=_operator_bindings(loaded, tenant, instance_cfg, stand_manifest),
            )
        )
    return members


def _operator_bindings(
    spec: TestYaml, tenant: str, instance_cfg: InstanceConfig, stand_manifest: Manifest
) -> Bindings | None:
    """The bindings of a tenant's operator, for a spec that declares bindings."""
    if not (spec.identity_accounts or spec.identity_aliases):
        return None
    operator = stand_manifest.tenants.operator_of(tenant)
    if operator is None:
        return None
    session = open_session(operator, stand_manifest, resolve_endpoint().base_url)
    return Bindings(instance_cfg, client=session.client, tenant=tenant)


@pytest.fixture(scope="session", autouse=True)
def _write_coverage_inputs(instance_cfg: InstanceConfig) -> Iterator[None]:
    """The coverage gate reads what this run asserted, and what it was owed, from here."""
    yield
    out = artifact_dir(REPO_ROOT / ".artifacts")
    LEDGER.write(out / "metric_assertions.json")
    collect(instance_cfg, out)


@pytest.fixture(scope="module")
def spec(
    request: pytest.FixtureRequest,
    ch_seeder: CHSeeder,
    dbt_runner: DbtRunner,
    subjects: Subjects,
    caller: StandCaller,
    caller_session: PersonaSession,
    stand_manifest: Manifest,
    bindings: Bindings,
) -> SpecRun:
    name = getattr(request.module, "SPEC", None)
    if not name:
        raise pytest.UsageError(
            f"{request.module.__name__}: a spec module must set SPEC = '<fixture name>'"
        )
    module_dir = Path(request.module.__file__).parent
    substitutions = {
        "tenant": stand_manifest.tenant,
        "supervisor_email": caller_session.email,
        "supervisor_name": caller_session.person.display_name,
    }
    loaded = load(module_dir / f"{name}.test.yaml", substitutions=substitutions)
    if loaded.skip:
        pytest.skip(loaded.skip)
    neighbour = _neighbour(request, module_dir, substitutions, subjects)
    if request.node.get_closest_marker("own_tenant"):
        if neighbour is not None or request.node.get_closest_marker("shared_dataset"):
            raise pytest.UsageError(
                f"{request.module.__name__}: an own-tenant module neither shares a batch "
                "nor seeds a NEIGHBOUR"
            )
        return request.getfixturevalue("own_tenant_runs")[loaded.path]
    if request.node.get_closest_marker("shared_dataset"):
        if neighbour is not None:
            raise pytest.UsageError(
                f"{request.module.__name__}: a NEIGHBOUR spec seeds its own second tenant "
                "and cannot share a prepared batch"
            )
        prepared = request.getfixturevalue("shared_batch")
        return prepared[loaded.path]
    return run_spec(
        loaded,
        ch_seeder=ch_seeder,
        dbt_runner=dbt_runner,
        subjects=subjects,
        caller=caller,
        caller_email=caller_session.email,
        tenant=stand_manifest.tenant,
        bindings=bindings,
        ledger=LEDGER,
        neighbour=neighbour,
    )


def _neighbour(
    request: pytest.FixtureRequest,
    module_dir: Path,
    substitutions: dict[str, str],
    subjects: Subjects,
) -> Neighbour | None:
    name = getattr(request.module, "NEIGHBOUR", None)
    if not name:
        return None
    loaded = load(
        module_dir / f"{name}.test.yaml",
        substitutions={**substitutions, "tenant": NEIGHBOUR_TENANT},
    )
    if loaded.skip or loaded.identity_accounts or loaded.identity_aliases:
        raise pytest.UsageError(
            f"{request.module.__name__}: NEIGHBOUR names a skipped spec or one with bindings, "
            "which a neighbour does not seed"
        )
    return Neighbour(spec=loaded, subjects=subjects.for_tenant(NEIGHBOUR_TENANT))


@pytest.fixture(autouse=True)
def _complete_every_row(request: pytest.FixtureRequest) -> Iterator[None]:
    """Applies to tests that read through `spec`; checks their rows at the end."""
    if "spec" not in request.fixturenames:
        yield
        return
    run: SpecRun = request.getfixturevalue("spec")
    run.begin(request.node.name)
    yield
    run.end()
