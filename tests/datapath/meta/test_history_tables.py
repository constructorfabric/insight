"""Every relation a full refresh cannot reproduce is tagged `history`, and listed.

A snapshot, a `full_refresh=false` model or a model that writes a value once and
keeps it holds rows that exist nowhere else: rebuilding it from what Bronze holds
today loses them. The tag is what keeps such a model out of a rebuild.

An append-only model is where such rows hide, and nothing in its SQL tells the two
kinds apart — so each one is decided by name: tagged `history`, or listed below as
rebuildable from its inputs.
"""

from __future__ import annotations

from typing import Any

import pytest
from insight_datapath.dbt_parse import Manifest, parse_project

TAG = "history"

#: Append-only models whose every row a rebuild derives again from Bronze or from a
#: `history` relation above them.
REBUILDABLE_APPEND_MODELS = frozenset(
    {
        "active_directory__identity_inputs",
        "active_directory__manager_identity_inputs",
        "active_directory__person_attribute_claims",
        "allure__categories",
        "allure__category_matchers",
        "allure__defect_test_results",
        "allure__defects",
        "allure__launch_environment",
        "allure__launch_errors",
        "allure__launches",
        "allure__test_cases",
        "allure__test_results",
        "bamboohr__identity_inputs",
        "bamboohr__person_attribute_claims",
        "bitbucket_cloud__identity_inputs",
        "chatgpt_team__ai_assistant_usage",
        "chatgpt_team__ai_credit_usage",
        "chatgpt_team__ai_dev_usage",
        "chatgpt_team__identity_inputs",
        "class_quality_analyses",
        "class_quality_files",
        "class_quality_line_coverage",
        "claude_enterprise__ai_assistant_usage",
        "claude_enterprise__ai_dev_usage",
        "claude_team__ai_assistant_usage",
        "claude_team__ai_dev_usage",
        "claude_team__identity_inputs",
        "cursor__ai_dev_usage",
        "github__identity_inputs",
        "github_directory__identity_inputs",
        "gitlab__account_identity_inputs",
        "gitlab__identity_inputs",
        "hubspot__crm_accounts",
        "hubspot__crm_activities",
        "hubspot__crm_associations",
        "hubspot__crm_contacts",
        "hubspot__crm_deals",
        "hubspot__crm_field_history",
        "hubspot__crm_leads",
        "hubspot__crm_pipelines",
        "hubspot__crm_property_definitions",
        "hubspot__crm_teams",
        "hubspot__crm_tickets",
        "hubspot__crm_users",
        "hubspot__identity_inputs",
        "jira__availability_events",
        "jira__comment_lifecycle_events",
        "jira__identity_inputs",
        "jira__task_comments",
        "jira__task_field_metadata",
        "jira__task_worklogs",
        "jira__worklog_lifecycle_events",
        "ms_entra__identity_inputs",
        "ms_entra__person_attribute_claims",
        "mtr_quality_file_coverage",
        "mtr_quality_project_coverage",
        "outline__identity_inputs",
        "seed_identity_inputs_from_cursor",
        "slack__identity_inputs",
        "sonarqube__analyses",
        "sonarqube__attempts",
        "sonarqube__files",
        "sonarqube__line_coverage",
        "sonarqube__snapshots",
        "youtrack__identity_inputs",
        "zoom__guest_identity_inputs",
        "zoom__identity_inputs",
        "zoom__meeting_sessions",
        "zulip_proxy__identity_inputs",
    }
)

Models = dict[str, dict[str, Any]]


@pytest.fixture(scope="module")
def models(tmp_path_factory: pytest.TempPathFactory) -> Models:
    manifest: Manifest = parse_project(tmp_path_factory.mktemp("history"))
    return {n["name"]: n for n in manifest["nodes"].values() if n["resource_type"] == "model"}


def _tagged(node: dict[str, Any]) -> bool:
    return TAG in node["config"]["tags"]


def _appends(node: dict[str, Any]) -> bool:
    config = node["config"]
    return (
        config["materialized"] == "incremental" and config.get("incremental_strategy") == "append"
    )


def _keeps_history(node: dict[str, Any]) -> bool:
    """An incremental model refusing a full refresh — a `table` model is rebuilt on
    every run whatever its `full_refresh` says."""
    config = node["config"]
    return config.get("full_refresh") is False and config["materialized"] == "incremental"


def test_a_snapshot_or_a_model_refusing_a_full_refresh_is_tagged(models: Models) -> None:
    untagged = sorted(name for name, n in models.items() if _keeps_history(n) and not _tagged(n))

    assert not untagged, f"add tags=['{TAG}'] to: {untagged}"


def test_every_append_only_model_is_decided(models: Models) -> None:
    """A new append-only model fails here until its author says which kind it is."""
    undecided = sorted(
        name
        for name, n in models.items()
        if _appends(n) and not _tagged(n) and name not in REBUILDABLE_APPEND_MODELS
    )

    assert not undecided, (
        f"tag as '{TAG}' if a rebuild cannot reproduce its rows, "
        f"else add to REBUILDABLE_APPEND_MODELS: {undecided}"
    )


def test_the_rebuildable_list_names_untagged_append_models(models: Models) -> None:
    stale = sorted(
        name
        for name in REBUILDABLE_APPEND_MODELS
        if name not in models or _tagged(models[name]) or not _appends(models[name])
    )

    assert not stale, f"no longer an untagged append-only model: {stale}"


def test_every_seat_model_the_price_check_dates_from_refuses_a_full_refresh(
    models: Models,
) -> None:
    """assert_ai_invoiced_seats_receive_a_price skips months before a population's
    first seat row, so a rebuild that dropped past seat rows would hide findings."""
    seat_models = sorted(
        name for name, n in models.items() if "silver:class_ai_overage" in n["config"]["tags"]
    )
    exposed = [name for name in seat_models if not _keeps_history(models[name])]

    assert seat_models, "no model feeds class_ai_overage"
    assert not exposed, f"make incremental with full_refresh=false: {exposed}"


def test_a_tagged_model_is_a_snapshot_or_an_incremental_model_refusing_a_full_refresh(
    models: Models,
) -> None:
    """Snapshots included: a major connector bump dispatches a full refresh."""
    exposed = sorted(name for name, n in models.items() if _tagged(n) and not _keeps_history(n))

    assert not exposed, f"make incremental with full_refresh=false: {exposed}"
