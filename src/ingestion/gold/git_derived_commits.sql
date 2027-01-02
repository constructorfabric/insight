{{ config(
    materialized='table',
    engine=insight_engine('MergeTree'),
    order_by=['insight_tenant_id', 'data_source', 'commit_hash'],
    schema=var('gold_database'),
    settings={'allow_nullable_key': 1},
    tags=['gold'],
    query_settings=metric_serving_query_settings()
) }}

-- Commits whose work is already counted on another commit. The evidence build
-- excludes them from both the commit and the line figures, so the two
-- describe the same set of authored changes and one change counts once.
--
-- Two reasons, one grain — (insight_tenant_id, data_source, commit_hash, reason):
--
-- * merge_result: the commit a merged pull request produced on its
--   destination — a squash result, or the last rebased copy. Its content is
--   the request's branch commits, which carry the credit. Marked only when
--   EVERY linked commit was collected: with partial coverage the result
--   commit is the only complete record of the work, so it stays counted
--   (the overlap with the collected originals over-counts until coverage
--   completes, which never loses work or per-author credit — the content
--   dedup on file oids still folds the overlapping lines). The result hash
--   is never marked when it is itself a linked commit: a fast-forward merge
--   promotes an original, which stays authored.
--
-- * patch_duplicate: a commit whose diff content (patch id) an earlier commit
--   IN THE SAME REPOSITORY already carries — a rebase copy or a cherry-pick.
--   Scoped to the repository because a patch id identifies likely-duplicate
--   content, not lineage: the same small diff applied independently to two
--   unrelated repositories is two authored changes. The earliest commit
--   wins, so the work lands in the period it was first authored; a
--   merge-result commit never wins, so a same-day squash cannot displace its
--   original. Commits without a patch id (a source that reports none, or a
--   row collected before the source did) have unknown identity and are never
--   collapsed.
--
--   INVARIANT: the committer date ranks after the author date and before the
--   hash. A rebase and a cherry-pick both PRESERVE the author date, so the
--   copies this rule exists to rank tie on `first_seen_date` alone; without a
--   second real key the original would be chosen by comparing hashes.
--
-- Merge commits themselves (two parents) never enter the evidence commit set,
-- so they need no row here.

WITH
merge_results AS (
    SELECT DISTINCT
        insight_tenant_id,
        data_source,
        commit_hash
    FROM {{ ref('git_merge_results') }}
    WHERE is_fully_collected
),
-- One row per commit per repository: patch ids rank within a repository, so a
-- duplicate patch in an unrelated repository is untouched. A hash present in
-- two connected repositories ranks once per repository; DISTINCT below folds
-- the outcome back to the hash grain the anti-join reads.
commit_patches AS (
    SELECT
        insight_tenant_id,
        data_source,
        project_key,
        repo_slug,
        commit_hash,
        min(patch_id) AS commit_patch_id,
        min(date) AS first_seen_date,
        min(committer_date) AS first_carried_date
    FROM {{ ref('class_git_commits') }} FINAL
    WHERE is_merge_commit = 0
      AND coalesce(patch_id, '') != ''
      AND date IS NOT NULL
    GROUP BY insight_tenant_id, data_source, project_key, repo_slug, commit_hash
),
patch_duplicates AS (
    SELECT DISTINCT
        insight_tenant_id,
        data_source,
        commit_hash
    FROM (
        SELECT
            insight_tenant_id,
            data_source,
            commit_hash,
            row_number() OVER (
                PARTITION BY insight_tenant_id, data_source, project_key, repo_slug, commit_patch_id
                ORDER BY is_merge_result, first_seen_date, first_carried_date, commit_hash
            ) AS authored_rank
        FROM (
            SELECT
                insight_tenant_id,
                data_source,
                project_key,
                repo_slug,
                commit_hash,
                commit_patch_id,
                first_seen_date,
                first_carried_date,
                if(
                    (insight_tenant_id, data_source, commit_hash) IN (
                        SELECT insight_tenant_id, data_source, commit_hash
                        FROM merge_results
                    ),
                    1,
                    0
                ) AS is_merge_result
            FROM commit_patches
        )
    )
    WHERE authored_rank > 1
)

SELECT
    insight_tenant_id,
    data_source,
    commit_hash,
    'merge_result' AS reason
FROM merge_results

UNION ALL

SELECT
    insight_tenant_id,
    data_source,
    commit_hash,
    'patch_duplicate' AS reason
FROM patch_duplicates
