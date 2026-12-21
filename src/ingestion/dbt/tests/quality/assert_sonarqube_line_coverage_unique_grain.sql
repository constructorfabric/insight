SELECT
    insight_tenant_id,
    insight_source_id,
    project_key,
    branch,
    analysis_id,
    file_key,
    line_number,
    count() AS row_count,
    uniqExact(unique_key) AS distinct_unique_keys
FROM {{ ref('sonarqube__line_coverage') }} FINAL
GROUP BY
    insight_tenant_id,
    insight_source_id,
    project_key,
    branch,
    analysis_id,
    file_key,
    line_number
HAVING count() > 1
