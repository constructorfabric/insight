{{ config(
    materialized='table',
    schema='silver',
    engine=insight_engine('ReplacingMergeTree'),
    order_by=['unique_key'],
    tags=['silver']
) }}

SELECT
    a.insight_tenant_id,
    a.insight_source_id,
    a.project_key,
    a.branch,
    a.analysis_id,
    a.unique_key,
    a.analysis_date,
    a.revision,
    a.snapshot_status,
    a.reported_lines_to_cover,
    a.reported_uncovered_lines,
    a.reported_line_coverage_pct,
    a.reported_lines_to_cover AS lines_to_cover,
    if(
        a.reported_lines_to_cover >= a.reported_uncovered_lines,
        a.reported_lines_to_cover - a.reported_uncovered_lines,
        NULL
    ) AS covered_lines,
    a.reported_uncovered_lines AS uncovered_lines,
    a.reported_line_coverage_pct AS line_coverage_pct
FROM {{ ref('class_quality_analyses') }} AS a FINAL
