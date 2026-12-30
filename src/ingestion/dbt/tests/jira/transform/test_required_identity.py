"""A Jira row without the source or issue id its stream requires stops the transform.

Every Jira stream declares `insight_tenant_id` and `insight_source_id` required, and the
issue-level streams `jira_id`; bronze still holds them as `Nullable(String)`.
The models read the source and issue id through `CAST(... AS String)`, so a NULL
fails the run instead of becoming an empty source or issue. A missing tenant
builds and is reported by the tenant tests instead (`test_missing_tenant.py`).
"""

from __future__ import annotations

import pytest
from batch import case
from conftest import Scenario
from helpers import census_entry, issue

# Reads the source and issue id of `jira_issue` through CAST; `+` builds
# the staging models it joins.
SELECTOR = "+jira__issue_availability_state"
NULL_REJECTED = "Cannot convert NULL value to non-Nullable type"


@pytest.mark.parametrize("column", ["insight_source_id", "jira_id"])
def test_an_issue_row_missing_its_identity_fails_the_run(scenario: Scenario, column: str) -> None:
    scenario.seed(fields=[], issues=[{**issue("TST-1", jira_id="1001"), column: None}])

    attempt = scenario.warehouse.dbt_status("run", "--select", SELECTOR)

    assert not attempt.success, f"should fail on a NULL {column}"
    assert NULL_REJECTED in attempt.log, f"should name the NULL conversion for {column}:\n{attempt.log}"


# The shared build selecting SELECTOR over this row is the run that must succeed.
@case(fields=[], issues=[issue("TST-1", jira_id="1001")])
def test_an_issue_row_with_its_identity_builds(scenario: Scenario) -> None:
    rows = scenario.warehouse.rows(
        "SELECT jira_id FROM staging.jira__issue_availability_state WHERE insight_source_id = {src:String}",
        {"src": scenario.source},
    )

    assert [r["jira_id"] for r in rows] == ["1001"], rows


@pytest.mark.parametrize("column", ["insight_source_id", "jira_id"])
def test_a_census_row_missing_its_identity_fails_the_key_map(scenario: Scenario, column: str) -> None:
    """The census arm of the key map reads both through CAST as well."""
    scenario.seed(fields=[], issues=[], census=[{**census_entry("ARC-7", jira_id="9007"), column: None}])

    attempt = scenario.warehouse.dbt_status("run", "--select", "+jira__issue_key_ids")

    assert not attempt.success, f"should fail on a NULL census {column}"
    assert NULL_REJECTED in attempt.log, f"should name the NULL conversion for census {column}:\n{attempt.log}"
