{{ config(
    severity='warn',
    tags=['connector_quality', 'sonarqube'],
    store_failures=true,
    meta={
        'title': 'Each snapshot has the expected record, file and line counts',
        'domain': 'quality',
        'category': 'completeness',
        'tier': 'warn',
        'remediation': 'Compare the file snapshot with its completion record. Check the destination logs before you repeat the read. A newer analysis can replace the source lines.'
    }
) }}

WITH findings AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        branch,
        analysis_id,
        'snapshot' AS record_kind,
        'sonarqube__snapshots' AS model_name,
        actual_records,
        expected_records
    FROM {{ ref('sonarqube__snapshots') }} FINAL
    WHERE actual_records != expected_records

    {% for kind, target in [('snapshot', 'sonarqube__snapshots'), ('file', 'sonarqube__files'), ('line', 'sonarqube__line_coverage')] %}
    UNION ALL

    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        branch,
        analysis_id,
        '{{ kind }}' AS record_kind,
        '{{ target }}' AS model_name,
        actual AS actual_records,
        expected AS expected_records
    FROM ({{ sonarqube_gaps(ref(target), audit=true) }})
    {% endfor %}
)

SELECT
    insight_tenant_id,
    insight_source_id,
    project_key,
    branch,
    analysis_id,
    record_kind,
    model_name,
    actual_records,
    expected_records,
    ifNull(attempts, 0) AS failures
FROM {{ without_removed_instances('findings', ['sonarqube']) }} AS findings
LEFT JOIN {{ ref('sonarqube__attempts') }} FINAL
    USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id, model_name)
