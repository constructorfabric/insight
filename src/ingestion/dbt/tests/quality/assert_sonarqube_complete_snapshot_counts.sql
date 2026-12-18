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

SELECT
    insight_tenant_id,
    insight_source_id,
    project_key,
    branch,
    analysis_id,
    'snapshot' AS record_kind,
    actual_records,
    expected_records
FROM {{ ref('sonarqube__snapshots') }} FINAL
WHERE actual_records != expected_records

{% for kind, target in [('file', 'sonarqube__files'), ('line', 'sonarqube__line_coverage')] %}
UNION ALL

SELECT
    insight_tenant_id,
    insight_source_id,
    project_key,
    branch,
    analysis_id,
    '{{ kind }}' AS record_kind,
    actual_count AS actual_records,
    expected AS expected_records
FROM ({{ sonarqube_pending(ref(target), kind, exhausted=true) }})
{% endfor %}
