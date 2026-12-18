{{ config(
    materialized='table',
    schema='silver',
    engine=insight_engine('ReplacingMergeTree'),
    order_by=['unique_key'],
    tags=['silver']
) }}
-- depends_on: {{ ref('sonarqube__files') }}

SELECT
    insight_tenant_id,
    insight_source_id,
    project_key,
    branch,
    analysis_id,
    unique_key,
    analysis_date,
    revision,
    file_key,
    file_path,
    reported_lines_to_cover,
    reported_uncovered_lines,
    reported_line_coverage_pct
FROM (
    {{ union_by_tag('silver:class_quality_files', none) }}
) AS candidates
