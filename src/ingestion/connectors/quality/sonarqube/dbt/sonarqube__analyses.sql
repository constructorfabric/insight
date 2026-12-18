{{ config(
    materialized='table',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree'),
    order_by=['unique_key'],
    tags=['sonarqube', 'silver:class_quality_analyses']
) }}

WITH analyses AS (
    SELECT
        {{ bronze_tenant('b.insight_tenant_id') }} AS insight_tenant_id,
        ifNull(b.insight_source_id, '') AS insight_source_id,
        ifNull(b.project_key, '') AS project_key,
        ifNull(b.branch, '') AS branch,
        b.analysis_id AS analysis_id,
        b.unique_key AS unique_key,
        parseDateTime64BestEffortOrNull(JSONExtractString(b.metadata, 'date'), 3, 'UTC') AS analysis_date,
        nullIf(b.revision, '') AS revision
    FROM {{ source('bronze_sonarqube', 'project_data') }} AS b FINAL
    WHERE b.record_type = 'analysis' AND b.analysis_id != ''
),

snapshots AS (
    SELECT
        {{ bronze_tenant('b.insight_tenant_id') }} AS insight_tenant_id,
        ifNull(b.insight_source_id, '') AS insight_source_id,
        ifNull(b.project_key, '') AS project_key,
        ifNull(b.branch, '') AS branch,
        b.analysis_id AS analysis_id,
        countIf(b.record_type NOT IN ('complete', 'incomplete', 'unavailable')) AS actual_records,
        maxIf(JSONExtract(b.metadata, 'records', 'Nullable(UInt64)'), b.record_type = 'complete') AS expected_records,
        count() AS snapshot_rows,
        maxIf(toUInt64OrNull(JSONExtractString(b.metadata, 'value')),
              b.file_key = '' AND b.record_type = 'measure' AND JSONExtractString(b.metadata, 'metric') = 'lines_to_cover') AS measured,
        maxIf(toUInt64OrNull(JSONExtractString(b.metadata, 'value')),
              b.file_key = '' AND b.record_type = 'measure' AND JSONExtractString(b.metadata, 'metric') = 'uncovered_lines') AS missed,
        maxIf(toFloat64OrNull(JSONExtractString(b.metadata, 'value')),
              b.file_key = '' AND b.record_type = 'measure' AND JSONExtractString(b.metadata, 'metric') = 'line_coverage') AS percentage
    FROM {{ source('bronze_sonarqube', 'file_snapshots') }} AS b FINAL
    WHERE b.analysis_id != ''
    GROUP BY insight_tenant_id, insight_source_id, project_key, branch, analysis_id
)

SELECT
    a.insight_tenant_id,
    a.insight_source_id,
    a.project_key,
    a.branch,
    a.analysis_id,
    a.unique_key,
    a.analysis_date,
    a.revision,
    multiIf(ifNull(s.snapshot_rows, 0) = 0, 'missing',
            s.actual_records = s.expected_records, 'complete', 'incomplete') AS snapshot_status,
    if(snapshot_status = 'complete', s.measured, NULL) AS reported_lines_to_cover,
    if(snapshot_status = 'complete', s.missed, NULL) AS reported_uncovered_lines,
    if(snapshot_status = 'complete', s.percentage, NULL) AS reported_line_coverage_pct
FROM analyses AS a
LEFT JOIN snapshots AS s USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
