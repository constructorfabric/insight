{{ config(
    materialized='table',
    schema='silver',
    engine=insight_engine('ReplacingMergeTree'),
    order_by=['unique_key'],
    tags=['silver']
) }}

SELECT
    f.insight_tenant_id,
    f.insight_source_id,
    f.project_key,
    f.branch,
    f.analysis_id,
    f.unique_key,
    f.analysis_date,
    f.revision,
    f.file_key,
    f.file_path,
    f.reported_lines_to_cover,
    f.reported_uncovered_lines,
    f.reported_line_coverage_pct,
    f.reported_lines_to_cover AS lines_to_cover,
    if(
        f.reported_lines_to_cover >= f.reported_uncovered_lines,
        f.reported_lines_to_cover - f.reported_uncovered_lines,
        NULL
    ) AS covered_lines,
    f.reported_uncovered_lines AS uncovered_lines,
    f.reported_line_coverage_pct AS line_coverage_pct
FROM {{ ref('class_quality_files') }} AS f FINAL
