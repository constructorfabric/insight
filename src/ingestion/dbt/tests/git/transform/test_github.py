"""Two tenants with the same GitHub source, repository, commit and pull request ids stay apart from bronze to gold."""

from __future__ import annotations

from git_rows import EMAIL, GOLD, ci_measures, commits, expected, key, measures, pull_requests
from two_tenants import OTHER_TENANT, TENANT, TENANTS, Warehouse

BRONZE = "bronze_github"
DATA_SOURCE = "insight_github"
REPO = "acme/platform"
CLONE = f"https://github.com/{REPO}.git"
ACCOUNT = 4242
PR = 7
MERGE = "f" * 40
EXTRACTED = "2026-01-10T00:00:00"


def _sha(name: str) -> str:
    return name.ljust(40, "0")


def _commit(
    case: Warehouse, tenant: str, sha: str, added: int, extracted: str = EXTRACTED, merge: bool = False
) -> None:
    case.insert(
        f"{BRONZE}.commits",
        tenant,
        {
            "unique_key": key(tenant, CLONE, sha),
            "repository": CLONE,
            "sha": sha,
            "message": f"change of {tenant}",
            "authored_date": "2026-01-02T09:00:00Z",
            "committed_date": "2026-01-02T09:00:00Z",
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
    if merge:
        return
    case.insert(
        f"{BRONZE}.file_changes",
        tenant,
        {
            "unique_key": key(tenant, CLONE, sha, "src/a.py"),
            "repository": CLONE,
            "sha": sha,
            "committed_date": "2026-01-02T09:00:00Z",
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
    case: Warehouse, tenant: str, linked: list[str], extracted: str = EXTRACTED, merge: str = MERGE
) -> None:
    case.insert(
        f"{BRONZE}.pull_requests",
        tenant,
        {
            "unique_key": key(tenant, REPO, PR),
            "id": 9000 + PR,
            "number": PR,
            "repo_full_name": REPO,
            "state": "closed",
            "title": f"request of {tenant}",
            "author_login": "author",
            "author_id": ACCOUNT,
            "head_ref": "feature",
            "base_ref": "main",
            "merge_commit_sha": merge,
            "created_at": "2026-01-02T08:00:00Z",
            "updated_at": "2026-01-02T13:00:00Z",
            "closed_at": "2026-01-02T13:00:00Z",
            "merged_at": "2026-01-02T13:00:00Z",
        },
        extracted,
    )
    case.insert(
        f"{BRONZE}.pull_request_diff_stats",
        tenant,
        {
            "unique_key": key(tenant, REPO, "diff_stats", PR),
            "pull_number": PR,
            "repo_full_name": REPO,
            "additions": 1,
            "deletions": 0,
            "changed_files": 1,
            "updated_at": "2026-01-02T13:00:00Z",
            "author_email": EMAIL,
            "author_login": "author",
            "author_id": ACCOUNT,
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
                "pull_number": PR,
                "repo_full_name": REPO,
                "author_name": "Example Author",
                "author_email": EMAIL,
                "authored_date": "2026-01-02T09:00:00Z",
                "committed_date": "2026-01-02T09:00:00Z",
            },
            extracted,
        )


def _workflow_run(case: Warehouse, tenant: str, run: int, sha: str) -> None:
    case.insert(
        f"{BRONZE}.workflow_runs",
        tenant,
        {
            "unique_key": key(tenant, REPO, "run", run, 1),
            "collected_at": "2026-01-10T00:00:00Z",
            "id": run,
            "run_attempt": 1,
            "repo_full_name": REPO,
            "name": "CI",
            "workflow_id": 10,
            "event": "push",
            "status": "completed",
            "conclusion": "success",
            "head_branch": "main",
            "head_sha": sha,
            "actor_login": "author",
            "actor_id": ACCOUNT,
            "run_number": run,
            "workflow_path": ".github/workflows/ci.yml",
            "pull_request_numbers": "[]",
            "run_started_at": "2026-01-02T10:00:00Z",
            "created_at": "2026-01-02T10:00:00Z",
            "updated_at": "2026-01-02T10:03:00Z",
        },
    )


def _activity(case: Warehouse, tenant: str, added: list[int], extracted: str = EXTRACTED) -> None:
    shas = [_sha(f"c{index}") for index in range(len(added))]
    for sha, lines in zip(shas, added, strict=True):
        _commit(case, tenant, sha, lines, extracted)
    _commit(case, tenant, MERGE, 0, extracted, merge=True)
    _pull_request(case, tenant, shas, extracted)


def test_each_tenant_reads_only_its_own_github_activity(case: Warehouse) -> None:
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
                "author_email": EMAIL,
                "merge_commit_hash": MERGE,
            }
        ]
        for tenant in TENANTS
    }
    assert measures(case) == {
        OTHER_TENANT: expected(commit_count=1, lines_added=3, pr_commit_count=1, pr_merged=1),
        TENANT: expected(commit_count=2, lines_added=15, pr_commit_count=2, pr_merged=1),
    }


def test_a_tenant_still_reaches_gold_with_rows_older_than_another_tenants_watermark(case: Warehouse) -> None:
    _activity(case, TENANT, [10, 5], extracted="2026-01-10T00:00:00")
    case.build(GOLD)
    _activity(case, OTHER_TENANT, [3], extracted="2026-01-05T00:00:00")
    case.build(GOLD)

    assert commits(case, DATA_SOURCE)[OTHER_TENANT] == [{"commit_hash": _sha("c0"), "lines_added": 3}]
    assert [row["title"] for row in pull_requests(case, DATA_SOURCE)[OTHER_TENANT]] == [f"request of {OTHER_TENANT}"]
    assert measures(case) == {
        OTHER_TENANT: expected(commit_count=1, lines_added=3, pr_commit_count=1, pr_merged=1),
        TENANT: expected(commit_count=2, lines_added=15, pr_commit_count=2, pr_merged=1),
    }


def test_a_squash_result_is_derived_only_in_the_tenant_whose_request_produced_it(case: Warehouse) -> None:
    squash = _sha("5a")
    for tenant in TENANTS:
        _commit(case, tenant, _sha("c0"), 4)
        _commit(case, tenant, squash, 4 if tenant == TENANT else 6)
    _pull_request(case, TENANT, [_sha("c0")], merge=squash)
    case.build(GOLD)

    derived = case.by_tenant(
        "SELECT insight_tenant_id, commit_hash, reason FROM insight.git_derived_commits"
        f" WHERE data_source = '{DATA_SOURCE}' ORDER BY insight_tenant_id"
    )

    assert derived == {OTHER_TENANT: [], TENANT: [{"commit_hash": squash, "reason": "merge_result"}]}, derived
    assert measures(case, ("commit_count", "lines_added")) == {
        OTHER_TENANT: expected(commit_count=2, lines_added=10),
        TENANT: expected(commit_count=1, lines_added=4),
    }


def test_a_partly_collected_squash_supersedes_file_changes_only_in_its_own_tenant(case: Warehouse) -> None:
    squash = _sha("5a")
    for tenant in TENANTS:
        _commit(case, tenant, _sha("c0"), 4)
        _commit(case, tenant, squash, 9)
    _pull_request(case, TENANT, [_sha("c0"), _sha("c9")], merge=squash)
    case.build(GOLD)

    superseded = case.by_tenant(
        "SELECT insight_tenant_id, commit_hash, file_path FROM insight.git_superseded_file_changes"
        f" WHERE data_source = '{DATA_SOURCE}' ORDER BY insight_tenant_id"
    )

    assert superseded == {OTHER_TENANT: [], TENANT: [{"commit_hash": squash, "file_path": "src/a.py"}]}, superseded
    assert measures(case, ("commit_count", "lines_added")) == {
        OTHER_TENANT: expected(commit_count=2, lines_added=13),
        TENANT: expected(commit_count=2, lines_added=4),
    }


def test_ci_runs_match_only_commits_their_own_tenant_collected(case: Warehouse) -> None:
    _commit(case, TENANT, _sha("c0"), 3)
    _workflow_run(case, OTHER_TENANT, 1, _sha("c0"))
    for run in (1, 2):
        _workflow_run(case, TENANT, run, _sha("c0"))
    case.build("+ci_metric_observations")

    assert ci_measures(case) == {
        OTHER_TENANT: [{"measure_key": "runs", "value": 1}],
        TENANT: [{"measure_key": "runs", "value": 2}, {"measure_key": "runs_matched_commit", "value": 2}],
    }
