{{ config(
    tags=['connector_quality', 'sonarqube'],
    severity='warn',
    store_failures=true,
    meta={
        'title': 'Silver holds each complete SonarQube analysis',
        'domain': 'quality',
        'category': 'completeness',
        'tier': 'warn',
        'remediation': 'Check the input rows and the insert errors for the analysis. Run a full refresh after you correct the cause.'
    }
) }}

-- depends_on: {{ ref('sonarqube__snapshots') }}
{% set pairs = [
    ('sonarqube__analyses', 'class_quality_analyses'),
    ('sonarqube__files', 'class_quality_files'),
    ('sonarqube__line_coverage', 'class_quality_line_coverage'),
    ('class_quality_analyses', 'mtr_quality_project_coverage'),
    ('class_quality_files', 'mtr_quality_file_coverage')
] %}

WITH findings AS (
    SELECT
        '' AS insight_tenant_id,
        '' AS insight_source_id,
        '' AS project_key,
        '' AS branch,
        '' AS analysis_id,
        '' AS model_name,
        toUInt64(0) AS expected,
        toUInt64(0) AS actual
    WHERE false

    {% for source_name, target_name in pairs %}
    {% set source_relation = ref(source_name) %}
    {% set target_relation = ref(target_name) %}
    {% if not execute or (load_relation(source_relation) and load_relation(target_relation)) %}
    UNION ALL

    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        branch,
        analysis_id,
        '{{ target_name }}' AS model_name,
        expected,
        actual
    FROM (
        {{ sonarqube_gaps(target_relation, source_relation, audit=true) }}
    )
    {% endif %}
    {% endfor %}
)

SELECT
    insight_tenant_id,
    insight_source_id,
    project_key,
    branch,
    analysis_id,
    model_name,
    expected,
    actual,
    ifNull(attempts, 0) AS failures
FROM {{ without_removed_instances('findings', ['sonarqube']) }} AS findings
LEFT JOIN {{ ref('sonarqube__attempts') }} FINAL
    USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id, model_name)
