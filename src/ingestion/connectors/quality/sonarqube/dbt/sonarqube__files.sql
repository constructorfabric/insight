{{ config(
    materialized='table',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree'),
    order_by=['unique_key'],
    tags=['sonarqube', 'silver:class_quality_files']
) }}

WITH components AS (
    SELECT
        {{ bronze_tenant('b.insight_tenant_id') }} AS insight_tenant_id,
        ifNull(b.insight_source_id, '') AS insight_source_id,
        ifNull(b.project_key, '') AS project_key,
        ifNull(b.branch, '') AS branch,
        b.analysis_id AS analysis_id,
        ifNull(b.file_key, '') AS file_key,
        minIf(b.unique_key, b.record_type = 'component') AS unique_key,
        maxIf(JSONExtractString(b.metadata, 'path'), b.record_type = 'component') AS file_path,
        maxIf(toUInt64OrNull(JSONExtractString(b.metadata, 'value')),
              b.record_type = 'measure' AND JSONExtractString(b.metadata, 'metric') = 'lines_to_cover') AS reported_lines_to_cover,
        maxIf(toUInt64OrNull(JSONExtractString(b.metadata, 'value')),
              b.record_type = 'measure' AND JSONExtractString(b.metadata, 'metric') = 'uncovered_lines') AS reported_uncovered_lines,
        maxIf(toFloat64OrNull(JSONExtractString(b.metadata, 'value')),
              b.record_type = 'measure' AND JSONExtractString(b.metadata, 'metric') = 'line_coverage') AS reported_line_coverage_pct
    FROM {{ source('bronze_sonarqube', 'file_snapshots') }} AS b FINAL
    WHERE b.analysis_id != '' AND b.file_key != '' AND b.record_type IN ('component', 'measure')
    GROUP BY insight_tenant_id, insight_source_id, project_key, branch, analysis_id, file_key
    HAVING countIf(b.record_type = 'component' AND JSONExtractString(b.metadata, 'qualifier') IN ('FIL', 'UTS')) > 0
)

SELECT
    a.insight_tenant_id AS insight_tenant_id,
    a.insight_source_id AS insight_source_id,
    a.project_key AS project_key,
    a.branch AS branch,
    a.analysis_id AS analysis_id,
    c.unique_key,
    a.analysis_date,
    a.revision,
    c.file_key,
    c.file_path,
    c.reported_lines_to_cover,
    c.reported_uncovered_lines,
    c.reported_line_coverage_pct
FROM components AS c
INNER JOIN {{ ref('sonarqube__analyses') }} AS a FINAL USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
WHERE a.snapshot_status = 'complete'
