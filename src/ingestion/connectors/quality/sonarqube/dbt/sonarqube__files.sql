{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    query_settings=instance_query_settings({
        'max_bytes_before_external_group_by': 500000000,
        'max_bytes_before_external_sort': 500000000,
    }),
    tags=['sonarqube']
) }}

WITH records AS (
    SELECT
        {{ bronze_tenant('b.insight_tenant_id') }} AS insight_tenant_id,
        ifNull(b.insight_source_id, '') AS insight_source_id,
        ifNull(b.project_key, '') AS project_key,
        ifNull(b.branch, '') AS branch,
        b.analysis_id AS analysis_id,
        ifNull(b.file_key, '') AS file_key,
        b.unique_key AS unique_key,
        b.record_type AS record_type,
        JSONExtractString(b.metadata, 'path') AS path,
        JSONExtractString(b.metadata, 'qualifier') AS qualifier,
        JSONExtractString(b.metadata, 'metric') AS metric,
        JSONExtractString(b.metadata, 'value') AS metric_value
    FROM {{ source('bronze_sonarqube', 'file_snapshots') }} AS b {% if not is_incremental() %}FINAL{% endif %}
    {% if is_incremental() %}
    PREWHERE b._airbyte_extracted_at > {{ instance_incremental_watermark('_airbyte_extracted_at', ['b.insight_tenant_id', 'b.insight_source_id']) }}
    {% endif %}
    WHERE b.analysis_id != '' AND b.file_key != '' AND b.record_type IN ('component', 'measure')
    {% if is_incremental() %}
    ORDER BY b._airbyte_extracted_at DESC
    LIMIT 1 BY b.unique_key
    {% endif %}
),

components AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        branch,
        analysis_id,
        file_key,
        minIf(unique_key, record_type = 'component') AS component_key,
        maxIf(path, record_type = 'component') AS file_path,
        maxIf(toUInt64OrNull(metric_value), metric = 'lines_to_cover') AS reported_lines_to_cover,
        maxIf(toUInt64OrNull(metric_value), metric = 'uncovered_lines') AS reported_uncovered_lines,
        maxIf(toFloat64OrNull(metric_value), metric = 'line_coverage') AS reported_line_coverage_pct
    FROM records
    GROUP BY insight_tenant_id, insight_source_id, project_key, branch, analysis_id, file_key
    HAVING countIf(record_type = 'component' AND qualifier IN ('FIL', 'UTS')) > 0
)

SELECT
    c.insight_tenant_id AS insight_tenant_id,
    c.insight_source_id AS insight_source_id,
    c.project_key AS project_key,
    c.branch AS branch,
    c.analysis_id AS analysis_id,
    c.component_key AS unique_key,
    s.analysis_date AS analysis_date,
    s.revision AS revision,
    c.file_key AS file_key,
    c.file_path AS file_path,
    c.reported_lines_to_cover AS reported_lines_to_cover,
    c.reported_uncovered_lines AS reported_uncovered_lines,
    c.reported_line_coverage_pct AS reported_line_coverage_pct,
    s._airbyte_extracted_at AS _airbyte_extracted_at,
    s._version AS _version
FROM components AS c
INNER JOIN {{ ref('sonarqube__snapshots') }} AS s FINAL USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
WHERE s.snapshot_status = 'complete'
