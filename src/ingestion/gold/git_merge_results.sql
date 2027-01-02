{{ config(
    materialized='table',
    engine=insight_engine('MergeTree'),
    order_by=['insight_tenant_id', 'data_source', 'commit_hash'],
    schema=var('gold_database'),
    settings={'allow_nullable_key': 1},
    tags=['gold'],
    query_settings=metric_serving_query_settings()
) }}

-- The commit that each merged pull request produced on its destination: a
-- squash result, or the last rebased copy. git_derived_commits reads the
-- requests with full coverage of the branch, and git_superseded_file_changes
-- reads the requests with partial coverage. A request with no linked commit
-- collected has no row: its result is the only record of the work.

WITH
collected_branch_commits AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        repo_slug,
        data_source,
        commit_hash
    FROM {{ ref('class_git_commits') }} FINAL
    WHERE is_merge_commit = 0
),
pull_request_links AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        repo_slug,
        data_source,
        pr_id,
        groupUniqArray(commit_hash) AS linked_hashes,
        -- Collected in any repository of the connector family: a fork's copy
        -- of a branch commit is the same commit, and its rows carry the work.
        uniqExactIf(
            commit_hash,
            (insight_tenant_id, data_source, commit_hash) IN (
                SELECT insight_tenant_id, data_source, commit_hash
                FROM collected_branch_commits
            )
        ) AS collected_branch_commit_count
    FROM {{ ref('class_git_pull_requests_commits') }} FINAL
    GROUP BY insight_tenant_id, insight_source_id, project_key, repo_slug, data_source, pr_id
    HAVING collected_branch_commit_count > 0
),
merged_requests AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        repo_slug,
        data_source,
        pr_id,
        merge_commit_hash
    FROM {{ ref('class_git_pull_requests') }} FINAL
    WHERE state = 'MERGED'
      AND merge_commit_hash != ''
),
-- SAFETY: marking a commit removes its lines along with itself, so a prefix
-- that names more than one collected commit resolves to neither. Over-counting
-- the request is recoverable; deleting an unrelated author's work is not.
resolved_results AS (
    SELECT
        prs.insight_tenant_id AS insight_tenant_id,
        prs.insight_source_id AS insight_source_id,
        prs.project_key AS project_key,
        prs.repo_slug AS repo_slug,
        prs.data_source AS data_source,
        prs.pr_id AS pr_id,
        groupUniqArray(result.commit_hash) AS candidates,
        any(links.linked_hashes) AS linked_hashes,
        any(links.collected_branch_commit_count) AS collected_branch_commit_count
    FROM collected_branch_commits AS result
    INNER JOIN merged_requests AS prs
        ON {{ git_merge_result_match('prs', 'result') }}
    INNER JOIN pull_request_links AS links
        ON links.insight_tenant_id = prs.insight_tenant_id
        AND links.insight_source_id = prs.insight_source_id
        AND links.project_key = prs.project_key
        AND links.repo_slug = prs.repo_slug
        AND links.data_source = prs.data_source
        AND links.pr_id = prs.pr_id
    GROUP BY
        prs.insight_tenant_id,
        prs.insight_source_id,
        prs.project_key,
        prs.repo_slug,
        prs.data_source,
        prs.pr_id
    HAVING length(candidates) = 1
)

SELECT
    insight_tenant_id,
    insight_source_id,
    project_key,
    repo_slug,
    data_source,
    pr_id,
    arrayElement(candidates, 1) AS commit_hash,
    linked_hashes,
    collected_branch_commit_count = length(linked_hashes) AS is_fully_collected
FROM resolved_results
-- A fast-forward merge promotes an original, which stays authored.
WHERE NOT has(linked_hashes, arrayElement(candidates, 1))
