"""An unclaimed GitLab author address in two sources and two tenants builds and reads apart.

GitLab publishes each commit author address that no account claims as an unowned
commit email, one row for each tenant, source and address. The same address in two
sources of this tenant and in a neighbour tenant is three rows, not a duplicate.
"""

from __future__ import annotations

import pytest
from insight_datapath.spec_runner import SpecRun

pytestmark = pytest.mark.fixture

SPEC = "gitlab_unowned_author_beside_a_neighbour"
NEIGHBOUR = "../git/git_commits_gitlab"

ERIN = "erin@example.com"
SOURCE_GITLAB = {"key": "source", "value": "gitlab"}


def test_an_unclaimed_address_counts_its_commits_from_both_sources_of_this_tenant_only(
    spec: SpecRun,
) -> None:
    """One commit in each GitLab source here: 2. The neighbour's four commits under the
    same unclaimed address never join them."""
    r = spec.call(
        {
            "url": "/v1/metric-results",
            "method": "POST",
            "body": {
                "entity": {"type": "person", "ids": [ERIN]},
                "period": {"from": "2026-10-01", "to": "2026-10-02"},
                "metrics": [
                    {
                        "metric_key": "git.commits",
                        "views": [{"view": "breakdown", "dimensions": ["source"]}],
                    }
                ],
            },
        }
    )
    assert r.status == 200, r.payload

    sources = r.breakdown("git.commits")
    assert len(sources) == 1, f"source groups: {sources}"
    r.row("git.commits", "breakdown", entity_id=ERIN, dimensions=SOURCE_GITLAB).equals(value=2)
