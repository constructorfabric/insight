"""Two tenants with the same Bitbucket Cloud source, repository, commit, pull request and account ids stay apart from bronze to gold."""

from __future__ import annotations

import json
from datetime import datetime

import pytest
from git_rows import EMAIL, GOLD, ci_measures, commits, expected, key, measures, pull_requests
from two_tenants import DBT, OTHER_TENANT, TENANT, TENANTS, Warehouse

BRONZE = "bronze_bitbucket_cloud"
DATA_SOURCE = "insight_bitbucket_cloud"
REPO = "acme/platform"
CLONE = f"https://bitbucket.org/{REPO}.git"
ACCOUNT = "account-1"
PR = 7
MERGE = "f" * 40
TWIN_A = "abcdef012345".ljust(40, "a")
TWIN_B = "abcdef012345".ljust(40, "b")
EXTRACTED = "2026-01-10T00:00:00"
PR_MEASURES = ("pr_commit_count", "pr_merged")
COMMIT_MEASURES = ("commit_count", "lines_added")


def _sha(name: str) -> str:
    return name.ljust(40, "0")


def _commit(
    case: Warehouse,
    tenant: str,
    sha: str,
    added: int,
    extracted: str = EXTRACTED,
    merge: bool = False,
    committed: str = "2026-01-02T09:00:00Z",
) -> None:
    case.insert(
        f"{BRONZE}.commits",
        tenant,
        {
            "unique_key": key(tenant, CLONE, sha),
            "repository": CLONE,
            "sha": sha,
            "message": f"change of {tenant}",
            "authored_date": committed,
            "committed_date": committed,
            "author_name": "Example Author",
            "author_email": EMAIL,
            "committer_name": "Example Author",
            "committer_email": EMAIL,
            "parent_hashes": '["p1", "p2"]' if merge else '["p1"]',
            "is_merge": merge,
            "additions": added,
            "deletions": 0,
            "changed_files": 0 if merge else 1,
            "is_in_default_branch": True,
        },
        extracted,
    )
    if not merge:
        _file_change(case, tenant, sha, added, extracted, committed)


def _file_change(
    case: Warehouse,
    tenant: str,
    sha: str,
    added: int,
    extracted: str = EXTRACTED,
    committed: str = "2026-01-02T09:00:00Z",
) -> None:
    case.insert(
        f"{BRONZE}.file_changes",
        tenant,
        {
            "unique_key": key(tenant, CLONE, sha, "src/a.py"),
            "repository": CLONE,
            "sha": sha,
            "committed_date": committed,
            "filename": "src/a.py",
            "status": "modified",
            "additions": added,
            "deletions": 0,
            "changes": added,
            "is_binary": False,
            "pre_image_oid": f"pre-{sha}",
            "post_image_oid": f"post-{sha}",
        },
        extracted,
    )


def _pull_request(
    case: Warehouse,
    tenant: str,
    linked: list[str],
    extracted: str = EXTRACTED,
    merge: str = MERGE,
    merged_activity: bool = True,
) -> None:
    case.insert(
        f"{BRONZE}.pull_requests",
        tenant,
        {
            "unique_key": key(tenant, REPO, PR),
            "id": PR,
            "repo_full_name": REPO,
            "title": f"request of {tenant}",
            "state": "MERGED",
            "author_display_name": "Example Author",
            "author_account_id": ACCOUNT,
            "created_on": "2026-01-02T08:00:00Z",
            "updated_on": "2026-01-02T13:00:00Z" if merged_activity else None,
            "source_branch": "feature",
            "destination_branch": "main",
            "merge_commit_sha": merge,
        },
        extracted,
    )
    for sha in linked:
        case.insert(
            f"{BRONZE}.pull_request_commits",
            tenant,
            {
                "unique_key": key(tenant, REPO, PR, sha),
                "sha": sha,
                "pr_id": PR,
                "repo_full_name": REPO,
                "author_email": EMAIL,
                "author_name": "Example Author",
                "committed_date": "2026-01-02T09:00:00Z",
            },
            extracted,
        )
    if merged_activity:
        case.insert(
            f"{BRONZE}.pull_request_activity",
            tenant,
            {
                "unique_key": key(tenant, REPO, PR, "update", "2026-01-02T13%3A00%3A00Z"),
                "pr_id": PR,
                "repo_full_name": REPO,
                "kind": "update",
                "event_date": "2026-01-02T13:00:00Z",
                "update_state": "MERGED",
            },
            extracted,
        )


def _commit_author(case: Warehouse, tenant: str) -> None:
    case.insert(
        f"{BRONZE}.commit_authors",
        tenant,
        {
            "unique_key": key(tenant, "author", EMAIL),
            "collected_at": "2026-01-10T00:00:00Z",
            "repo_full_name": REPO,
            "author_email": EMAIL,
            "author_account_id": ACCOUNT,
            "author_display_name": "Example Author",
            "last_committed_date": "2026-01-02T09:00:00Z",
        },
    )


def _activity(case: Warehouse, tenant: str, added: list[int], extracted: str = EXTRACTED) -> None:
    shas = [_sha(f"c{index}") for index in range(len(added))]
    for sha, lines in zip(shas, added, strict=True):
        _commit(case, tenant, sha, lines, extracted)
    _commit(case, tenant, MERGE, 0, extracted, merge=True)
    _pull_request(case, tenant, shas, extracted, merge=MERGE[:12])


def test_each_tenant_reads_only_its_own_bitbucket_activity(case: Warehouse) -> None:
    _activity(case, OTHER_TENANT, [3])
    _activity(case, TENANT, [10, 5])
    case.build(GOLD)

    assert commits(case, DATA_SOURCE) == {
        OTHER_TENANT: [{"commit_hash": _sha("c0"), "lines_added": 3}],
        TENANT: [{"commit_hash": _sha("c0"), "lines_added": 10}, {"commit_hash": _sha("c1"), "lines_added": 5}],
    }
    assert pull_requests(case, DATA_SOURCE) == {
        tenant: [
            {
                "pr_number": PR,
                "title": f"request of {tenant}",
                "state": "MERGED",
                "author_email": "",
                "merge_commit_hash": MERGE[:12],
            }
        ]
        for tenant in TENANTS
    }
    assert measures(case, COMMIT_MEASURES) == {
        OTHER_TENANT: expected(commit_count=1, lines_added=3),
        TENANT: expected(commit_count=2, lines_added=15),
    }
    assert measures(case, PR_MEASURES, entity="") == {
        OTHER_TENANT: expected(pr_commit_count=1, pr_merged=1),
        TENANT: expected(pr_commit_count=2, pr_merged=1),
    }


def test_a_tenant_still_reaches_gold_with_rows_older_than_another_tenants_watermark(case: Warehouse) -> None:
    _activity(case, TENANT, [10, 5], extracted="2026-01-10T00:00:00")
    case.build(GOLD)
    _activity(case, OTHER_TENANT, [3], extracted="2026-01-05T00:00:00")
    case.build(GOLD)

    assert commits(case, DATA_SOURCE)[OTHER_TENANT] == [{"commit_hash": _sha("c0"), "lines_added": 3}]
    assert [row["title"] for row in pull_requests(case, DATA_SOURCE)[OTHER_TENANT]] == [f"request of {OTHER_TENANT}"]
    assert measures(case, COMMIT_MEASURES) == {
        OTHER_TENANT: expected(commit_count=1, lines_added=3),
        TENANT: expected(commit_count=2, lines_added=15),
    }
    assert measures(case, PR_MEASURES, entity="") == {
        OTHER_TENANT: expected(pr_commit_count=1, pr_merged=1),
        TENANT: expected(pr_commit_count=2, pr_merged=1),
    }


def test_a_commit_email_owned_only_in_another_tenant_is_still_unowned_here(case: Warehouse) -> None:
    for tenant in TENANTS:
        _activity(case, tenant, [3])
    _commit_author(case, TENANT)
    case.build("+bitbucket_cloud__unowned_commit_emails")

    owners = case.by_tenant(
        "SELECT insight_tenant_id, account_id FROM staging.bitbucket_cloud__account_emails"
        f" WHERE email = '{EMAIL}' ORDER BY insight_tenant_id"
    )
    unowned = case.by_tenant(
        "SELECT insight_tenant_id, email FROM staging.bitbucket_cloud__unowned_commit_emails ORDER BY insight_tenant_id"
    )

    assert owners == {OTHER_TENANT: [], TENANT: [{"account_id": ACCOUNT}]}, owners
    assert unowned == {OTHER_TENANT: [{"email": EMAIL}], TENANT: []}, unowned


def test_a_merge_time_is_recovered_from_the_tenants_own_merge_commit(case: Warehouse) -> None:
    landed = {OTHER_TENANT: "2026-01-02T11:00:00Z", TENANT: "2026-01-02T12:00:00Z"}
    for tenant in TENANTS:
        _commit(case, tenant, MERGE, 0, merge=True, committed=landed[tenant])
        _pull_request(case, tenant, [], merge=MERGE[:12], merged_activity=False)
    case.build("+class_git_pull_requests")

    closed = case.by_tenant(
        "SELECT insight_tenant_id, closed_on FROM silver.class_git_pull_requests FINAL"
        f" WHERE data_source = '{DATA_SOURCE}' ORDER BY insight_tenant_id"
    )

    assert closed == {
        tenant: [{"closed_on": datetime.fromisoformat(landed[tenant].removesuffix("Z"))}] for tenant in TENANTS
    }, closed


def test_a_shortened_squash_result_is_derived_only_in_the_tenant_whose_request_produced_it(case: Warehouse) -> None:
    squash = _sha("5a")
    for tenant in TENANTS:
        _commit(case, tenant, _sha("c0"), 4)
        _commit(case, tenant, squash, 4 if tenant == TENANT else 6)
    _pull_request(case, TENANT, [_sha("c0")], merge=squash[:12])
    case.build(GOLD)

    derived = case.by_tenant(
        "SELECT insight_tenant_id, commit_hash, reason FROM insight.git_derived_commits"
        f" WHERE data_source = '{DATA_SOURCE}' ORDER BY insight_tenant_id"
    )

    assert derived == {OTHER_TENANT: [], TENANT: [{"commit_hash": squash, "reason": "merge_result"}]}, derived
    assert measures(case, COMMIT_MEASURES) == {
        OTHER_TENANT: expected(commit_count=2, lines_added=10),
        TENANT: expected(commit_count=1, lines_added=4),
    }


@pytest.mark.parametrize(
    ("collected", "linked", "merge"),
    [
        pytest.param(["c0", "c1"], ["c0", "c1"], _sha("c1")[:12], id="fast-forward"),
        pytest.param(["c0", "c1"], ["c0", "c1", "c9"], _sha("c1")[:12], id="fast-forward of a partly collected branch"),
        pytest.param(["c0", TWIN_A, TWIN_B], ["c0"], TWIN_A[:12], id="ambiguous prefix"),
        pytest.param(
            ["c0", TWIN_A, TWIN_B], ["c0", "c9"], TWIN_A[:12], id="ambiguous prefix on a partly collected branch"
        ),
        pytest.param(["5a"], ["c9"], _sha("5a")[:12], id="no linked commit collected"),
    ],
)
def test_a_merge_result_that_repeats_no_known_work_stays_counted(
    case: Warehouse, collected: list[str], linked: list[str], merge: str
) -> None:
    for name in collected:
        _commit(case, TENANT, _sha(name), 4)
    # INVARIANT: the file rows of a commit can arrive when its commit row does not.
    _file_change(case, TENANT, _sha("c9"), 4)
    _pull_request(case, TENANT, [_sha(name) for name in linked], merge=merge)
    case.build(GOLD)

    marked = case.rows("SELECT commit_hash FROM insight.git_derived_commits")
    superseded = case.rows("SELECT commit_hash, file_path FROM insight.git_superseded_file_changes")

    assert (marked, superseded) == ([], []), f"should mark nothing for {merge!r}: {marked}, {superseded}"


def test_partial_squash_matches_paths_within_budget_despite_unrelated_files(case: Warehouse) -> None:
    branch, missing, squash = _sha("c0"), _sha("c1"), _sha("5a")
    _commit(case, TENANT, branch, 4)
    _commit(case, TENANT, squash, 6)
    _pull_request(case, TENANT, [branch, missing], merge=squash[:12])
    case.build("+git_superseded_file_changes")

    case.client.command(
        "INSERT INTO silver.class_git_file_changes (unique_key, insight_tenant_id, data_source, commit_hash, file_path)"
        " SELECT toString(number), {tenant:String}, {source:String}, lower(hex(SHA1(toString(number)))),"
        " concat('src/', toString(number), '.py') FROM numbers(1000000)",
        parameters={"tenant": TENANT, "source": DATA_SOURCE},
    )
    manifest = json.loads((DBT / "target/manifest.json").read_text())
    model = manifest["nodes"]["model.ingestion.git_superseded_file_changes"]
    settings = model["config"]["query_settings"]
    assert settings["query_plan_join_swap_table"] == "false"
    rows = case.client.query(model["compiled_code"], settings=settings | {"max_memory_usage": 100_000_000}).result_rows

    assert rows == [(TENANT, DATA_SOURCE, squash, "src/a.py")], rows


def test_a_merge_result_resolves_within_budget_despite_unrelated_commits(case: Warehouse) -> None:
    branch, squash = _sha("c0"), _sha("5a")
    _commit(case, TENANT, branch, 4)
    _commit(case, TENANT, squash, 4)
    _pull_request(case, TENANT, [branch], merge=squash[:12])
    case.build("+git_merge_results")

    case.client.command(
        "INSERT INTO silver.class_git_commits SELECT * EXCEPT number"
        " REPLACE (toString(number) AS unique_key, lower(hex(SHA1(toString(number)))) AS commit_hash)"
        " FROM (SELECT *, arrayJoin(range(1000000)) AS number FROM silver.class_git_commits"
        " WHERE commit_hash = {branch:String})",
        parameters={"branch": branch},
    )
    manifest = json.loads((DBT / "target/manifest.json").read_text())
    model = manifest["nodes"]["model.ingestion.git_merge_results"]
    settings = model["config"]["query_settings"] | {"max_memory_usage": 250_000_000}
    results = list(case.client.query(model["compiled_code"], settings=settings).named_results())

    resolved = [(row["pr_id"], row["commit_hash"], row["linked_hashes"], row["is_fully_collected"]) for row in results]
    assert resolved == [(PR, squash, [branch], 1)], results


def _pipeline(case: Warehouse, tenant: str, run: int, sha: str) -> None:
    case.insert(
        f"{BRONZE}.pipelines",
        tenant,
        {
            "unique_key": key(tenant, REPO, f"{{pipe-{run}}}"),
            "collected_at": "2026-01-10T00:00:00Z",
            "uuid": f"{{pipe-{run}}}",
            "build_number": run,
            "run_number": 1,
            "repo_full_name": REPO,
            "state_name": "COMPLETED",
            "result_name": "SUCCESSFUL",
            "state_stage": "",
            "target_ref": "main",
            "target_commit_sha": sha,
            "target_type": "pipeline_ref_target",
            "selector_type": "branches",
            "selector_pattern": "main",
            "source_branch": "",
            "trigger_name": "PUSH",
            "creator_account_id": ACCOUNT,
            "creator_display_name": "Example Author",
            "duration_in_seconds": 180,
            "created_on": "2026-01-02T10:00:00.000000Z",
            "run_creation_date": "2026-01-02T10:00:00.123456789Z",
            "completed_on": "2026-01-02T10:03:00.123456789Z",
        },
    )


def test_ci_runs_match_only_commits_their_own_tenant_collected(case: Warehouse) -> None:
    _commit(case, TENANT, _sha("c0"), 3)
    _pipeline(case, OTHER_TENANT, 1, _sha("c0"))
    for run in (1, 2):
        _pipeline(case, TENANT, run, _sha("c0"))
    case.build("+ci_metric_observations")

    assert ci_measures(case) == {
        OTHER_TENANT: [{"measure_key": "runs", "value": 1}],
        TENANT: [{"measure_key": "runs", "value": 2}, {"measure_key": "runs_matched_commit", "value": 2}],
    }
