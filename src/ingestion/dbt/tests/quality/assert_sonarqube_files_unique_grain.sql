SELECT
    insight_tenant_id,
    insight_source_id,
    project_key,
    branch,
    analysis_id,
    file_key,
    count() AS row_count,
    uniqExact(unique_key) AS distinct_unique_keys
FROM {{ ref('sonarqube__files') }} FINAL
GROUP BY
    insight_tenant_id,
    insight_source_id,
    project_key,
    branch,
    analysis_id,
    file_key
HAVING count() > 1
