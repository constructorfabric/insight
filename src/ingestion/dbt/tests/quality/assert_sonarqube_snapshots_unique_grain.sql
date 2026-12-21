SELECT
    insight_tenant_id,
    insight_source_id,
    project_key,
    branch,
    analysis_id,
    count() AS row_count,
    uniqExact(unique_key) AS distinct_unique_keys
FROM {{ ref('sonarqube__snapshots') }} FINAL
GROUP BY
    insight_tenant_id,
    insight_source_id,
    project_key,
    branch,
    analysis_id
HAVING count() > 1
