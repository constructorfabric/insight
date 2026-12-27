-- Build-integrity check (untagged → error severity under `dbt build`).
-- git_metric_evidence reads one row per (insight_tenant_id, data_source,
-- commit_hash) from this relation. A second row counts the commit twice in
-- every commit and line measure.
SELECT
    insight_tenant_id,
    data_source,
    commit_hash,
    count() AS row_count
FROM {{ ref('git_authored_commit_sizes') }}
GROUP BY insight_tenant_id, data_source, commit_hash
HAVING count() > 1
