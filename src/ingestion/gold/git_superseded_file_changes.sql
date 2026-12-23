{{ config(
    materialized='table',
    engine=insight_engine('MergeTree'),
    order_by=['insight_tenant_id', 'data_source', 'commit_hash'],
    schema=var('gold_database'),
    settings={'allow_nullable_key': 1},
    tags=['gold'],
    query_settings=metric_serving_query_settings(
        query_settings_overrides={'query_plan_join_swap_table': 'false'}
    )
) }}

-- Paths on a merge-result commit whose work a COLLECTED commit of the same
-- pull request already carries. The content dedup cannot reach them: a squash
-- re-applies its branch as one span, and when only PART of the branch was
-- collected the span matches no collected commit's own transition, so both
-- the original and the squash's copy of it count.
--
-- Only PARTIAL coverage reaches this model. With every linked commit collected
-- the whole squash is already excluded as a derived commit
-- (git_derived_commits), and with none collected it is the only record of the
-- work and every path of it must count.
--
-- Suppressed per PATH, not per commit: the squash is the only record of the
-- commits that were never collected, so its rows for paths no collected commit
-- touched stay. What cannot be recovered is a lost commit's delta on a path a
-- collected commit also touched — that work is unknowable, and undercounting
-- it is the deliberate trade against counting the collected commit's lines
-- twice.
--
-- The join to the file-change class is what restricts the branch side to
-- collected commits: an uncollected commit reaches no file row.

WITH linked_commits AS (
    SELECT
        insight_tenant_id,
        data_source,
        commit_hash,
        linked_hash
    FROM {{ ref('git_merge_results') }}
    ARRAY JOIN linked_hashes AS linked_hash
    WHERE NOT is_fully_collected
)
SELECT DISTINCT
    result.insight_tenant_id AS insight_tenant_id,
    result.data_source AS data_source,
    result.commit_hash AS commit_hash,
    branch_change.file_path AS file_path
FROM {{ ref('class_git_file_changes') }} AS branch_change FINAL
INNER JOIN linked_commits AS result
    ON branch_change.insight_tenant_id IS NOT DISTINCT FROM result.insight_tenant_id
    AND branch_change.data_source = result.data_source
    AND branch_change.commit_hash = result.linked_hash
