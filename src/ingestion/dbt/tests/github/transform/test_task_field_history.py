"""`github__task_field_history` and the two staging tables it reads.

The model is one statement with many joins over the two tables. Without size
statistics from an earlier run, `parallel_hash` takes a hash table per thread
for each join, also over empty input.

A sync builds the three models whenever bronze issues hold rows, also when the
issue field catalogue or the timeline is still empty. Bronze keeps a row per
repository name of an issue, and an event matches its issue by that name.
"""

from __future__ import annotations

import json
import re

import pytest
from conftest import DBT, SOURCE, TENANT, Warehouse
from dbt.cli.main import dbtRunner

MODEL = "github__task_field_history"
CHAIN = ("github__task_history_issues", "github__task_history_events", MODEL)
SYNC_SELECTOR = "tag:github+"
REPO = "example-org/example-repo"
RENAMED_REPO = "example-org/renamed-repo"
EXTRACTED = "2026-01-10T00:00:00"


def _issue(case: Warehouse, issue_id: int, number: int, repo: str = REPO, extracted: str = EXTRACTED) -> None:
    case.insert(
        "issues",
        TENANT,
        {
            "unique_key": f"{TENANT}-{SOURCE}-{repo}-issue-{issue_id}",
            "id": issue_id,
            "number": number,
            "repo_full_name": repo,
            "title": f"Example issue {number}",
            "author_login": "example-user",
            "author_id": 101,
            "assignee_ids": "101",
            "created_at": "2026-01-02T09:00:00Z",
        },
        extracted,
    )


def _event(case: Warehouse, number: int, event_id: str, event_type: str, event_at: str, repo: str = REPO) -> None:
    case.insert(
        "issue_timeline_events",
        TENANT,
        {
            "unique_key": f"{TENANT}-{SOURCE}-{repo}-issue-{number}-{event_id}",
            "event_id": event_id,
            "event_type": event_type,
            "event_at": event_at,
            "item_number": number,
            "repo_full_name": repo,
            "actor_login": "example-user",
            "actor_id": 101,
            "target_login": "example-user",
            "target_id": 101,
        },
        EXTRACTED,
    )


def test_history_builds_within_a_memory_budget_on_many_threads(case: Warehouse) -> None:
    _issue(case, 7001, 1)
    _issue(case, 7002, 2)
    _event(case, 1, "EV_1", "ClosedEvent", "2026-01-03T10:00:00Z")
    _event(case, 1, "EV_2", "ReopenedEvent", "2026-01-03T10:00:00Z")
    _event(case, 2, "EV_3", "UnassignedEvent", "2026-01-04T10:00:00Z")
    case.build(f"+{MODEL}")

    assert (
        dbtRunner()
        .invoke(
            ["compile", "--project-dir", str(DBT), "--profiles-dir", str(case.profile), "--quiet", "--select", MODEL]
        )
        .success
    )
    manifest = json.loads((DBT / "target/manifest.json").read_text())
    model = manifest["nodes"][f"model.ingestion.{MODEL}"]
    settings = model["config"]["query_settings"]
    assert settings["join_algorithm"] == "hash"

    cold = {"collect_hash_table_stats_during_joins": 0, "max_threads": 8}
    budget = settings | cold | {"max_memory_usage": 100_000_000}
    rebuilt = case.client.query(model["compiled_code"], settings=budget).named_results()
    built = case.rows(f"SELECT unique_key FROM staging.{MODEL}")

    keys = sorted(r["unique_key"] for r in rebuilt)
    assert len(keys) > 3, f"the scenario built only {keys}"
    assert keys == sorted(r["unique_key"] for r in built)


def _issue_field(case: Warehouse) -> None:
    case.insert(
        "issue_fields",
        TENANT,
        {
            "unique_key": f"{TENANT}-{SOURCE}-example-org-issue-field-IFN_1",
            "org": "example-org",
            "field_id": "IFN_1",
            "field_database_id": "101",
            "field_name": "Example field",
        },
        EXTRACTED,
    )


def _unbuildable_in_a_sync(case: Warehouse) -> dict[str, str]:
    """name -> reason, for the node set and the check that a sync of the GitHub connector runs."""
    flags = ["--project-dir", str(DBT), "--profiles-dir", str(case.profile), "--quiet"]
    listed = dbtRunner().invoke(
        ["ls", *flags, "--resource-type", "model", "--output", "name", "--select", SYNC_SELECTOR]
    )
    assert listed.success, listed.exception
    selected = " ".join(listed.result)

    messages: list[str] = []
    checked = dbtRunner(callbacks=[lambda e: messages.append(e.info.msg)]).invoke(
        ["run-operation", *flags, "list_unbuildable_models", "--args", f"{{selected: '{selected}', reasons: true}}"]
    )
    assert checked.success, checked.exception
    return dict(m.groups() for m in map(re.compile(r"^unbuildable: (\S+) \((.*)\)$").match, messages) if m)


@pytest.mark.parametrize("empty", ["issue_fields", "issue_timeline_events"])
def test_a_first_sync_builds_the_history_while_a_side_table_is_empty(case: Warehouse, empty: str) -> None:
    for model in CHAIN:
        case.client.command(f"DROP TABLE IF EXISTS staging.{model}")
    _issue(case, 7001, 1)
    if empty != "issue_fields":
        _issue_field(case)
    if empty != "issue_timeline_events":
        _event(case, 1, "EV_1", "ClosedEvent", "2026-01-03T10:00:00Z")

    unbuildable = _unbuildable_in_a_sync(case)

    assert not {model: unbuildable[model] for model in CHAIN if model in unbuildable}
    case.build(" ".join(CHAIN))
    created = case.rows(f"SELECT field_id FROM staging.{MODEL} WHERE event_kind = 'synthetic_initial'")
    assert {"created", "state", "title"} <= {r["field_id"] for r in created}, created


def test_events_under_both_names_of_a_renamed_repository_stay_in_the_history(case: Warehouse) -> None:
    _issue(case, 7001, 1, repo=REPO, extracted="2026-01-05T00:00:00")
    _issue(case, 7001, 1, repo=RENAMED_REPO, extracted="2026-01-10T00:00:00")
    _event(case, 1, "EV_ASSIGNED", "AssignedEvent", "2026-01-03T10:00:00Z", repo=REPO)
    _event(case, 1, "EV_CLOSED", "ClosedEvent", "2026-01-08T10:00:00Z", repo=RENAMED_REPO)

    case.build(f"+{MODEL}")

    changes = case.rows(f"SELECT event_id, field_id FROM staging.{MODEL} WHERE event_kind = 'changelog'")
    assert {(r["event_id"], r["field_id"]) for r in changes} == {("EV_ASSIGNED", "assignees"), ("EV_CLOSED", "state")}
