"""The dbt manifests the meta checks read, each parsed once per session."""

from __future__ import annotations

import pytest
from insight_datapath.dbt_parse import Manifest, parse_project
from insight_datapath.topology import CLUSTER_MODE_VARIABLE


def _parse_for_topology(tmp_path_factory: pytest.TempPathFactory, *, clustered: bool) -> Manifest:
    workspace = tmp_path_factory.mktemp("clustered" if clustered else "standalone")
    with pytest.MonkeyPatch.context() as patch:
        patch.setenv(CLUSTER_MODE_VARIABLE, "true" if clustered else "false")
        # The flag reaches dbt through `env_var`, so a cache warmed under the other
        # topology would answer with the other topology's engines.
        return parse_project(workspace)


@pytest.fixture(scope="session")
def standalone_manifest(tmp_path_factory: pytest.TempPathFactory) -> Manifest:
    """The project as an install without a cluster creates it."""
    return _parse_for_topology(tmp_path_factory, clustered=False)


@pytest.fixture(scope="session")
def clustered_manifest(tmp_path_factory: pytest.TempPathFactory) -> Manifest:
    """The project as an install that declares a cluster creates it."""
    return _parse_for_topology(tmp_path_factory, clustered=True)
