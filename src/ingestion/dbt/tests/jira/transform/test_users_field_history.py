"""The user field history records a value appearing and a value being cleared.

`fields_history` diffs consecutive snapshot versions. A tracked column that is
NULL on one side must still diff against the value on the other, the way an
absent key does in `fields_history_raw`.
"""

from __future__ import annotations

from collections.abc import Iterator

from conftest import Scenario
from helpers import user
from phased import Build, phased

SELECTOR = "+jira__users_fields_history"
ACCOUNT = "acct-1"
EMAIL = "user@example.com"


def _snapshot_versions(scenario: Scenario, emails: list[str | None]) -> Iterator[Build]:
    # The snapshot refuses a full refresh, so versions an earlier run of this source left behind are deleted.
    snapshot_exists = scenario.warehouse.rows(
        "SELECT 1 FROM system.tables WHERE database = 'staging' AND name = 'jira__users_snapshot'"
    )
    if snapshot_exists:
        scenario.warehouse.execute(
            "DELETE FROM staging.jira__users_snapshot WHERE insight_source_id = {src:String}"
            " SETTINGS mutations_sync = 2",
            {"src": scenario.source},
        )

    for day, email in enumerate(emails, start=1):
        scenario.seed(fields=[], issues=[], users=[user(ACCOUNT, email=email, extracted_at=f"2026-01-0{day}T12:00:00")])
        yield Build(SELECTOR, full_refresh=False)


def _email_changes(scenario: Scenario) -> list[tuple[str, str]]:
    rows = scenario.warehouse.rows(
        "SELECT old_value, new_value FROM staging.jira__users_fields_history"
        " WHERE insight_source_id = {src:String} AND entity_id = {account:String} AND field_name = 'email'"
        " ORDER BY updated_at",
        {"src": scenario.source, "account": ACCOUNT},
    )
    return [(r["old_value"], r["new_value"]) for r in rows]


@phased
def test_an_email_that_appears_and_is_cleared_records_both_changes(scenario: Scenario) -> Iterator[Build]:
    yield from _snapshot_versions(scenario, [None, EMAIL, None])

    assert _email_changes(scenario) == [("", EMAIL), (EMAIL, "")]


@phased
def test_an_email_present_from_the_first_version_records_its_arrival(scenario: Scenario) -> Iterator[Build]:
    yield from _snapshot_versions(scenario, [EMAIL])

    assert _email_changes(scenario) == [("", EMAIL)]
