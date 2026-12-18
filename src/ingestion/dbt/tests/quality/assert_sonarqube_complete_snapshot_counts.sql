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
    actual_records,
    expected_records
FROM {{ ref('sonarqube__snapshots') }} FINAL
WHERE actual_records != expected_records
LIMIT 100
