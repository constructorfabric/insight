{{ config(
    tags=['connector_quality', 'sonarqube'],
    severity='warn',
    store_failures=true,
    meta={
        'title': 'Each SonarQube analysis reaches Silver within three attempts',
        'domain': 'quality',
        'category': 'completeness',
        'tier': 'warn',
        'remediation': 'Check the input rows and the insert errors for the analysis. Run a full refresh after you correct the cause.'
    }
) }}

{% set pairs = [
    ('sonarqube__analyses', 'class_quality_analyses'),
    ('sonarqube__files', 'class_quality_files'),
    ('sonarqube__line_coverage', 'class_quality_line_coverage'),
    ('class_quality_analyses', 'mtr_quality_project_coverage'),
    ('class_quality_files', 'mtr_quality_file_coverage')
] %}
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
    {{ sonarqube_silver_pending(source_relation, target_relation, exhausted=true) }}
)
{% endif %}
{% endfor %}
