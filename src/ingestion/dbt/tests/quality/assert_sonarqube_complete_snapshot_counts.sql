{{ config(
    severity='warn',
    tags=['connector_quality', 'sonarqube'],
    store_failures=true,
    meta={
        'title': 'Each complete snapshot has the expected number of records',
        'domain': 'quality',
        'category': 'completeness',
        'tier': 'warn',
        'remediation': 'Compare the file snapshot with its completion record. Check the destination logs before you repeat the read. A newer analysis can replace the source lines.'
    }
) }}

SELECT
    insight_tenant_id,
    insight_source_id,
    project_key,
    branch,
    analysis_id,
    countIf(record_type NOT IN ('complete', 'incomplete', 'unavailable')) AS actual_records,
    maxIf(JSONExtractUInt(metadata, 'records'), record_type = 'complete') AS expected_records
FROM {{ source('bronze_sonarqube', 'file_snapshots') }} FINAL
GROUP BY insight_tenant_id, insight_source_id, project_key, branch, analysis_id
HAVING countIf(record_type = 'complete') > 0 AND actual_records != expected_records
LIMIT 100
