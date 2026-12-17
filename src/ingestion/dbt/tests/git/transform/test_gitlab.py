"""Two tenants with the same GitLab source, project, commit, merge request and account ids stay apart from bronze to gold."""

from __future__ import annotations

import pytest
from git_rows import EMAIL, GOLD, WATERMARK_LEAK, ci_measures, commits, expected, key, measures, pull_requests
from two_tenants import OTHER_TENANT, TENANT, TENANTS, TenantLeak, Warehouse, assert_rows_or_leak

BRONZE = "bronze_gitlab"
DATA_SOURCE = "insight_gitlab"
PROJECT = 101
REPO = "acme/platform"
ACCOUNT = 700
MR = 7
MERGE = "f" * 40
EXTRACTED = "2026-01-10T00:00:00"


def _sha(name: str) -> str:
    return name.ljust(40, "0")


def _project(case: Warehouse, tenant: str, extracted: str = EXTRACTED) -> None:
    case.insert(
        f"{BRONZE}.repositories",
        tenant,
        {
            "unique_key": key(tenant, PROJECT),
            "id": PROJECT,
            "name": f"platform of {tenant}",
            "path": "platform",
            "path_with_namespace": REPO,
            "namespace_full_path": "acme",
            "default_branch": "main",
            "visibility": "private",
        },
        extracted,
    )


def _commit(
    case: Warehouse,
    tenant: str,
    sha: str,
    added: int,
    extracted: str = EXTRACTED,
    email: str = EMAIL,
    merge: bool = False,
) -> None:
    case.insert(
        f"{BRONZE}.commits",
        tenant,
        {
            "unique_key": key(tenant, PROJECT, sha),
            "project_id": PROJECT,
            "repository": f"https://gitlab.example.com/{REPO}.git",
            "repo_path": REPO,
            "sha": sha,
            "message": f"change of {tenant}",
            "authored_date": "2026-01-02T09:00:00Z",
            "committed_date": "2026-01-02T09:00:00Z",
            "author_name": "Example Author",
            "author_email": email,
            "committer_name": "Example Author",
            "committer_email": email,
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
        case.insert(
            f"{BRONZE}.file_changes",
            tenant,
            {
                "unique_key": key(tenant, PROJECT, sha, "src/a.py"),
                "project_id": PROJECT,
                "repository": f"https://gitlab.example.com/{REPO}.git",
                "repo_path": REPO,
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


def _merge_request(
    case: Warehouse, tenant: str, linked: list[str], extracted: str = EXTRACTED, squash: str = ""
) -> None:
    case.insert(
        f"{BRONZE}.pull_requests",
        tenant,
        {
            "unique_key": key(tenant, PROJECT, MR),
            "id": 9000 + MR,
            "iid": MR,
            "project_id": PROJECT,
            "title": f"request of {tenant}",
            "state": "merged",
            "author_id": ACCOUNT,
            "author_username": "author",
            "author_name": "Example Author",
            "source_branch": "feature",
            "target_branch": "main",
            "merge_commit_sha": "" if squash else MERGE,
            "squash_commit_sha": squash,
            "squash": bool(squash),
            "created_at": "2026-01-02T08:00:00Z",
            "updated_at": "2026-01-02T13:00:00Z",
            "merged_at": "2026-01-02T13:00:00Z",
        },
        extracted,
    )
    for sha in linked:
        case.insert(
            f"{BRONZE}.pull_request_commits",
            tenant,
            {
                "unique_key": key(tenant, PROJECT, MR, sha),
                "project_id": PROJECT,
                "mr_iid": MR,
                "mr_updated_at": "2026-01-02T13:00:00Z",
                "sha": sha,
                "author_name": "Example Author",
                "author_email": EMAIL,
                "authored_date": "2026-01-02T09:00:00Z",
                "committed_date": "2026-01-02T09:00:00Z",
            },
            extracted,
        )


def _user(case: Warehouse, tenant: str, email: str) -> None:
    case.insert(
        f"{BRONZE}.users",
        tenant,
        {
            "unique_key": key(tenant, ACCOUNT),
            "collected_at": "2026-01-10T00:00:00Z",
            "id": ACCOUNT,
            "username": "author",
            "name": "Example Author",
            "state": "active",
            "email": email,
            "public_email": "",
            "commit_email": "",
            "bot": False,
        },
    )


def _activity(case: Warehouse, tenant: str, added: list[int], extracted: str = EXTRACTED) -> None:
    shas = [_sha(f"c{index}") for index in range(len(added))]
    _project(case, tenant, extracted)
    for sha, lines in zip(shas, added, strict=True):
        _commit(case, tenant, sha, lines, extracted)
    _commit(case, tenant, MERGE, 0, extracted, merge=True)
    _merge_request(case, tenant, shas, extracted)


def test_each_tenant_reads_only_its_own_gitlab_activity(case: Warehouse) -> None:
    _activity(case, OTHER_TENANT, [3])
    _activity(case, TENANT, [10, 5])
    for tenant in TENANTS:
        _user(case, tenant, EMAIL)
    case.build(GOLD)

    assert commits(case, DATA_SOURCE) == {
        OTHER_TENANT: [{"commit_hash": _sha("c0"), "lines_added": 3}],
        TENANT: [{"commit_hash": _sha("c0"), "lines_added": 10}, {"commit_hash": _sha("c1"), "lines_added": 5}],
    }
    assert pull_requests(case, DATA_SOURCE) == {
        tenant: [
            {
                "pr_number": MR,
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
    for tenant in TENANTS:
        _user(case, tenant, EMAIL)
    case.build(GOLD)
    _activity(case, OTHER_TENANT, [3], extracted="2026-01-05T00:00:00")
    case.build(GOLD)

    assert commits(case, DATA_SOURCE)[OTHER_TENANT] == [{"commit_hash": _sha("c0"), "lines_added": 3}]
    assert [row["title"] for row in pull_requests(case, DATA_SOURCE)[OTHER_TENANT]] == [f"request of {OTHER_TENANT}"]
    assert measures(case) == {
        OTHER_TENANT: expected(commit_count=1, lines_added=3, pr_commit_count=1, pr_merged=1),
        TENANT: expected(commit_count=2, lines_added=15, pr_commit_count=2, pr_merged=1),
    }


def test_an_account_email_known_only_in_another_tenant_is_not_borrowed(case: Warehouse) -> None:
    for tenant in TENANTS:
        _activity(case, tenant, [3])
    _user(case, TENANT, EMAIL)
    case.build(f"{GOLD} gitlab__unowned_commit_emails")

    authors = {
        tenant: [row["author_email"] for row in rows] for tenant, rows in pull_requests(case, DATA_SOURCE).items()
    }
    unowned = case.by_tenant(
        "SELECT insight_tenant_id, email FROM staging.gitlab__unowned_commit_emails ORDER BY insight_tenant_id"
    )

    assert authors == {OTHER_TENANT: [""], TENANT: [EMAIL]}, authors
    assert unowned == {OTHER_TENANT: [{"email": EMAIL}], TENANT: []}, unowned
    assert measures(case, ("pr_merged",)) == {OTHER_TENANT: [], TENANT: expected(pr_merged=1)}


def test_a_squash_result_is_derived_only_in_the_tenant_whose_request_produced_it(case: Warehouse) -> None:
    squash = _sha("s")
    for tenant in TENANTS:
        _project(case, tenant)
        _user(case, tenant, EMAIL)
        _commit(case, tenant, _sha("c0"), 4)
        _commit(case, tenant, squash, 4 if tenant == TENANT else 6)
    _merge_request(case, TENANT, [_sha("c0")], squash=squash)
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


@pytest.mark.parametrize(
    "full_refresh",
    [pytest.param(False, marks=pytest.mark.xfail(strict=True, raises=TenantLeak, reason=WATERMARK_LEAK)), True],
    ids=["incremental", "full-refresh"],
)
def test_account_identity_inputs_keep_a_tenant_whose_history_is_older_than_another_tenants_watermark(
    case: Warehouse, full_refresh: bool
) -> None:
    _user(case, TENANT, EMAIL)
    case.build("+gitlab__account_identity_inputs")
    _user(case, OTHER_TENANT, EMAIL)
    case.build("+gitlab__accounts_snapshot")
    case.track_earlier("gitlab__accounts_snapshot", OTHER_TENANT)
    case.build("gitlab__accounts_fields_history")
    case.build("gitlab__account_identity_inputs", full_refresh=full_refresh)

    accounts = case.by_tenant(
        "SELECT DISTINCT toString(insight_tenant_id) AS insight_tenant_id, source_account_id"
        " FROM staging.gitlab__account_identity_inputs ORDER BY insight_tenant_id"
    )

    assert_rows_or_leak(accounts, {tenant: [{"source_account_id": str(ACCOUNT)}] for tenant in TENANTS}, OTHER_TENANT)


def _pipeline(case: Warehouse, tenant: str, run: int, sha: str) -> None:
    case.insert(
        f"{BRONZE}.pipelines",
        tenant,
        {
            "unique_key": key(tenant, PROJECT, "pipeline", run),
            "project_id": PROJECT,
            "repo_path": REPO,
            "id": run,
            "iid": run,
            "sha": sha,
            "ref": "main",
            "status": "success",
            "source": "push",
            "user_username": "author",
            "created_at": "2026-01-02T10:00:00Z",
            "updated_at": "2026-01-02T10:03:00Z",
            "started_at": "2026-01-02T10:00:00Z",
            "finished_at": "2026-01-02T10:03:00Z",
            "duration": 180,
        },
    )


def test_ci_runs_match_only_commits_their_own_tenant_collected(case: Warehouse) -> None:
    _project(case, TENANT)
    _commit(case, TENANT, _sha("c0"), 3)
    _pipeline(case, OTHER_TENANT, 1, _sha("c0"))
    for run in (1, 2):
        _pipeline(case, TENANT, run, _sha("c0"))
    case.build("+ci_metric_observations")

    assert ci_measures(case) == {
        OTHER_TENANT: [{"measure_key": "runs", "value": 1}],
        TENANT: [{"measure_key": "runs", "value": 2}, {"measure_key": "runs_matched_commit", "value": 2}],
    }
