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
        b.record_type AS record_type,
        b.revision AS revision,
        b._airbyte_extracted_at AS extracted_at,
        if(b.record_type = 'complete', b.metadata, NULL) AS marker,
        if(b.file_key = '' AND b.record_type = 'measure', JSONExtractString(b.metadata, 'metric'), NULL) AS metric,
        if(b.file_key = '' AND b.record_type = 'measure', JSONExtractString(b.metadata, 'value'), NULL) AS metric_value
    FROM {{ source('bronze_sonarqube', 'file_snapshots') }} AS b {% if not is_incremental() %}FINAL{% endif %}
    {% if is_incremental() %}
    PREWHERE b._airbyte_extracted_at > {{ instance_incremental_watermark('_airbyte_extracted_at', ['b.insight_tenant_id', 'b.insight_source_id']) }}
    {% endif %}
    WHERE b.analysis_id != ''
    {% if is_incremental() %}
    ORDER BY b._airbyte_extracted_at DESC
    LIMIT 1 BY b.unique_key
    {% endif %}
),

summaries AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        branch,
        analysis_id,
        concat(insight_tenant_id, '-', insight_source_id, '-', toJSONString([project_key, branch, assumeNotNull(analysis_id)])) AS unique_key,
        max(extracted_at) AS _airbyte_extracted_at,
        countIf(record_type NOT IN ('complete', 'incomplete', 'unavailable')) AS actual_records,
        max(JSONExtract(marker, 'records', 'Nullable(UInt64)')) AS expected_records,
        if(actual_records = expected_records, 'complete', 'incomplete') AS snapshot_status,
        max(parseDateTime64BestEffortOrNull(JSONExtractString(marker, 'date'), 3, 'UTC')) AS analysis_date,
        nullIf(argMax(revision, (record_type = 'complete', extracted_at)), '') AS revision,
        if(snapshot_status = 'complete',
           maxIf(toUInt64OrNull(metric_value), metric = 'lines_to_cover'), NULL) AS reported_lines_to_cover,
        if(snapshot_status = 'complete',
           maxIf(toUInt64OrNull(metric_value), metric = 'uncovered_lines'), NULL) AS reported_uncovered_lines,
        if(snapshot_status = 'complete',
           maxIf(toFloat64OrNull(metric_value), metric = 'line_coverage'), NULL) AS reported_line_coverage_pct
    FROM records
    GROUP BY insight_tenant_id, insight_source_id, project_key, branch, analysis_id
)

SELECT
    s.insight_tenant_id AS insight_tenant_id,
    s.insight_source_id AS insight_source_id,
    s.project_key AS project_key,
    s.branch AS branch,
    s.analysis_id AS analysis_id,
    s.unique_key AS unique_key,
    {% for column in [
        'analysis_date', 'revision', 'snapshot_status',
        'reported_lines_to_cover', 'reported_uncovered_lines', 'reported_line_coverage_pct'
    ] %}
    {% if is_incremental() %}
    if(p.snapshot_status = 'complete', p.{{ column }}, s.{{ column }}) AS {{ column }},
    {% else %}
    s.{{ column }} AS {{ column }},
    {% endif %}
    {% endfor %}
    s._airbyte_extracted_at AS _airbyte_extracted_at,
    toUInt64(toUnixTimestamp64Milli(s._airbyte_extracted_at)) AS _version
FROM summaries AS s
{% if is_incremental() %}
LEFT JOIN {{ this }} AS p FINAL ON s.unique_key = p.unique_key AND s.snapshot_status = 'incomplete'
{% endif %}
