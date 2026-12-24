"""The admin operator of the lead tenant an own-tenant tasks module reads in."""

from __future__ import annotations

import pytest
from insight_datapath.spec_runner import SpecRun
from insight_stand.manifest import Manifest
from insight_stand.personas import PersonaSession, open_session
from insight_stand.stand import resolve_endpoint


@pytest.fixture(scope="module")
def tenant_operator(spec: SpecRun, stand_manifest: Manifest) -> PersonaSession:
    """The stand's operator acts in the stand tenant, so a lead tenant's module uses its own."""
    operator = stand_manifest.tenants.operator_of(spec.tenant)
    if operator is None:
        raise pytest.UsageError(f"tenant {spec.tenant} has no admin operator in the stand seed")
    return open_session(operator, stand_manifest, resolve_endpoint().base_url)
