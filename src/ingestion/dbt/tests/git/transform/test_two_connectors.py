"""Two git connectors that share a source id, a repository and a request number stay apart in gold."""

from __future__ import annotations

import test_github as github
import test_gitlab as gitlab
from git_rows import GOLD
from two_tenants import TENANT, Warehouse


def _sha(name: str) -> str:
    return name.ljust(40, "0")


def test_a_request_resolves_only_from_the_linked_commits_of_its_own_connector(case: Warehouse) -> None:
    whole, partial = _sha("5a"), _sha("5b")
    for sha in (_sha("a0"), whole):
        github._commit(case, TENANT, sha, 4)
    github._pull_request(case, TENANT, [_sha("a0")], merge=whole)
    gitlab._project(case, TENANT)
    for sha in (_sha("b0"), partial):
        gitlab._commit(case, TENANT, sha, 4)
    gitlab._merge_request(case, TENANT, [_sha("b0"), _sha("b9")], squash=partial)
    case.build(GOLD)

    requests = case.rows("SELECT data_source, project_key, repo_slug, pr_id FROM silver.class_git_pull_requests FINAL")
    marked = case.rows("SELECT data_source, commit_hash FROM insight.git_derived_commits")
    superseded = case.rows("SELECT data_source, commit_hash FROM insight.git_superseded_file_changes")

    assert len(requests) == 2 and len({(r["project_key"], r["repo_slug"], r["pr_id"]) for r in requests}) == 1, requests
    assert (marked, superseded) == (
        [{"data_source": github.DATA_SOURCE, "commit_hash": whole}],
        [{"data_source": gitlab.DATA_SOURCE, "commit_hash": partial}],
    ), f"should mark only {whole} and supersede only {partial}: {marked}, {superseded}"
