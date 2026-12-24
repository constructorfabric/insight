from __future__ import annotations

from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace
from typing import Any, cast

import pytest
from insight_datapath.bindings import Bindings
from insight_datapath.caller import StandCaller
from insight_datapath.fixture_loader import IdentityAccount, TestYaml, load
from insight_datapath.spec_runner import OwnTenant, SpecRun, keyed_under, run_own_tenants
from insight_datapath.subjects import Subjects

METRICS = Path(__file__).parents[1] / "metrics"
FIRST = "1ead0000-0000-4000-8000-000000000001"
SECOND = "1ead0000-0000-4000-8000-000000000002"


def spec(tenant: str) -> TestYaml:
    return load(
        METRICS / "ci/ci_runs.test.yaml",
        substitutions={
            "tenant": tenant,
            "supervisor_email": "lead@example.com",
            "supervisor_name": "Test Lead",
        },
    )


def member(loaded: TestYaml, tenant: str, operator_tenant: str | None = None) -> OwnTenant:
    bindings = None
    if operator_tenant is not None:
        bindings = Bindings(cast(Any, None), client=cast(Any, None), tenant=operator_tenant)
    return OwnTenant(
        spec=loaded,
        subjects=cast(Subjects, SimpleNamespace(tenant_id=tenant)),
        caller=cast(StandCaller, None),
        caller_email="lead@example.com",
        bindings=bindings,
    )


def bound(tenant: str) -> TestYaml:
    return replace(
        spec(tenant),
        identity_accounts=[IdentityAccount("github", "source", "account", "lead@example.com")],
    )


def run(members: list[OwnTenant]) -> None:
    # Refusals come before the first write, so nothing below is ever reached.
    unused = cast(Any, None)
    run_own_tenants(members, ch_seeder=unused, dbt_runner=unused, ledger=unused)


def test_two_specs_never_share_a_tenant() -> None:
    with pytest.raises(ValueError, match="must not share a tenant"):
        run([member(spec(FIRST), FIRST), member(spec(FIRST), FIRST)])


def test_a_spec_with_bindings_and_no_operator_of_its_tenant_is_refused() -> None:
    with pytest.raises(ValueError, match="needs the operator of tenant"):
        run([member(bound(FIRST), FIRST)])


def test_a_spec_never_binds_through_the_operator_of_another_tenant() -> None:
    with pytest.raises(ValueError, match="its operator acts in tenant"):
        run([member(bound(FIRST), FIRST, operator_tenant=SECOND)])


def test_the_same_run_under_two_tenants_keeps_two_keys() -> None:
    first = keyed_under(spec(FIRST).bronze, FIRST)["bronze_github.workflow_runs"]
    second = keyed_under(spec(SECOND).bronze, SECOND)["bronze_github.workflow_runs"]

    assert [row["id"] for row in first] == [row["id"] for row in second]
    assert not {row["unique_key"] for row in first} & {row["unique_key"] for row in second}
    assert {row["insight_tenant_id"] for row in first} == {FIRST}


def test_an_own_tenant_run_refuses_to_bind() -> None:
    run = SpecRun(
        spec=spec(FIRST),
        caller=cast(StandCaller, None),
        tenant=FIRST,
        to_person_id={},
        to_email={},
        ledger=cast(Any, None),
        bindings=None,
    )
    account = IdentityAccount("github", "source", "account", "lead@example.com")
    with pytest.raises(RuntimeError, match="cannot bind or detach"):
        run.bind(account)
    with pytest.raises(RuntimeError, match="cannot bind or detach"):
        run.detach(account)
