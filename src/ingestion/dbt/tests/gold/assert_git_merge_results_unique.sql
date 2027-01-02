-- Build-integrity check (untagged → error severity under `dbt build`).
-- One row per pull request: a second row means that one request resolved to
-- two results, and each of them loses lines from every git size measure.
SELECT
    insight_tenant_id,
    insight_source_id,
    project_key,
    repo_slug,
    data_source,
    pr_id,
    count() AS copy_count
FROM {{ ref('git_merge_results') }}
GROUP BY insight_tenant_id, insight_source_id, project_key, repo_slug, data_source, pr_id
HAVING count() > 1
