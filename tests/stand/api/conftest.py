"""Fixtures for the endpoint contract tests.

Every resource a case needs is created through the same client the test uses
and removed afterwards, so tests stay one-case and order-independent. The rules
those fixtures obey — and why a stand needs a stricter version of them than the
in-process rig does — are in `scratch.py`.

The teardown deletes are deliberately unchecked. A delete-case test has already
removed its row, so a 404 in teardown is the expected outcome, not a failure to
report.
"""

from __future__ import annotations

import json
from collections.abc import Callable, Iterator
from pathlib import Path

import pytest
from insight_stand import (
    ADMIN_OPERATOR_FIXTURE,
    ApiClient,
    Manifest,
    PersonaSession,
    artifact_dir,
    default_manifest_path,
    identity_path,
)

from . import scratch
from .identity.views import built_in_role_id
from .operations import deployed_operations
from .schemas import PersonRole
from .v3.personal_lines import (  # noqa: F401  (fixtures for v3/ and tenancy/)
    personal_lines,
    personal_metric,
)

#: Written beside the coverage ledger at session end (see the root conftest for
#: the ledger itself). The gate compares the two, so it needs no import from
#: this suite at run time: it is a stdlib script over two JSON files, runnable
#: on a machine with no stand, no uv and no browser.
_ARTIFACTS = artifact_dir(Path(__file__).resolve().parents[3] / ".artifacts")
CATALOGUE_NAME = "stand_operations.json"


def pytest_sessionfinish(session: pytest.Session, exitstatus: int) -> None:
    """Export the operation catalogue, whatever the run's verdict was.

    Unconditionally, for the same reason the ledger is: a failing run's
    catalogue is still the right denominator, and making the gate's input depend
    on the suite's result is backwards.
    """
    del exitstatus

    chosen = session.config.getoption("--stand-manifest")
    manifest = Manifest.load(Path(str(chosen)) if chosen else default_manifest_path())

    _ARTIFACTS.mkdir(parents=True, exist_ok=True)
    (_ARTIFACTS / CATALOGUE_NAME).write_text(
        json.dumps(
            [
                # Both forms: the gate groups observed calls by `template`, and
                # `path` is what the sweep actually requested. See `Operation`.
                {"method": op.method, "path": op.path, "template": op.template}
                for op in deployed_operations(manifest.has_capability)
            ],
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )


@pytest.fixture
def plain_admin_session(
    admin_operator_session: PersonaSession, session_for: Callable[[str], PersonaSession]
) -> Iterator[PersonaSession]:
    """An admin who is not an owner: the dev lead, with `admin` for one test.

    The seed grants `admin` to the operator only, because the last-admin case in
    `test_conflicts.py` needs a sole admin. So the grant is a scratch row here.
    """
    session = session_for("dev_lead")
    operator = admin_operator_session.client
    created = operator.post(
        identity_path("/v1/person-roles"),
        json_body={
            "person_id": session.person.uuid,
            "role_id": built_in_role_id(operator, "admin"),
            "reason": "stand admin who is not an owner",
        },
    )
    assert created.status_code == 201, f"grant admin: {created.status_code} {created.text[:300]}"
    assignment = scratch.track(
        identity_path("/v1/person-roles"),
        "person_role_id",
        created.parse(PersonRole).person_role_id,
    )
    try:
        yield session
    finally:
        revoked = operator.delete(identity_path(f"/v1/person-roles/{assignment}"))
        assert revoked.status_code == 204, f"revoke admin: {revoked.status_code}"


@pytest.fixture
def api(lead_session: PersonaSession) -> ApiClient:
    """An authenticated client, for cases that are not about who is calling.

    A lead rather than an admin on purpose: every analytics operation but
    `/v1/usage/summary` is open to any authenticated
    caller — so an ordinary persona is what those endpoints actually face. The
    admin-only ones take `admin_operator_session` and use a lead for the refusal.
    """
    return lead_session.client


@pytest.fixture(scope="session", autouse=True)
def no_scratch_rows_survive(
    session_for: Callable[[str], PersonaSession],
) -> Iterator[None]:
    """Fail the session if any row this run created is still on the stand.

    Without this the mutation policy is a comment. A leaked row does not break
    the run that leaked it — it changes what the NEXT run sees, on a stand only
    reset by `test-stand down`. That is exactly the kind of failure that gets
    diagnosed as flakiness.

    Costs nothing when no scratch resource was created: the registries are empty,
    so it returns before asking `session_for` for anything and the browser
    journey and the 401 sweep never pay for a login they do not need.
    """
    yield

    if not scratch.issued_names() and not scratch.tracked_ids():
        return

    leaked = scratch.surviving_scratch_rows(
        analytics=session_for("dev_lead").client,
        identity=session_for(ADMIN_OPERATOR_FIXTURE).client,
    )
    assert not leaked, (
        "scratch resources survived the run — the stand is now dirty and the "
        "next run against it will see them:\n  " + "\n  ".join(leaked)
    )
