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

WITH analyses AS (
    SELECT
        {{ bronze_tenant('b.insight_tenant_id') }} AS insight_tenant_id,
        ifNull(b.insight_source_id, '') AS insight_source_id,
        ifNull(b.project_key, '') AS project_key,
        ifNull(b.branch, '') AS branch,
        b.analysis_id AS analysis_id,
        b.unique_key AS unique_key,
        parseDateTime64BestEffortOrNull(JSONExtractString(b.metadata, 'date'), 3, 'UTC') AS analysis_date,
        nullIf(b.revision, '') AS revision,
        b._airbyte_extracted_at AS extracted_at
    FROM {{ source('bronze_sonarqube', 'project_data') }} AS b {% if not is_incremental() %}FINAL{% endif %}
    {% if is_incremental() %}
    PREWHERE b._airbyte_extracted_at > {{ instance_incremental_watermark('_airbyte_extracted_at', ['b.insight_tenant_id', 'b.insight_source_id']) }}
    {% endif %}
    WHERE b.record_type = 'analysis' AND b.analysis_id != ''
    {% if is_incremental() %}

    UNION ALL

    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        branch,
        analysis_id,
        unique_key,
        analysis_date,
        revision,
        _airbyte_extracted_at AS extracted_at
    FROM {{ this }} FINAL
    WHERE (insight_tenant_id, insight_source_id, project_key, branch, analysis_id) IN (
        SELECT insight_tenant_id, insight_source_id, project_key, branch, analysis_id
        FROM {{ ref('sonarqube__snapshots') }} FINAL
        WHERE _airbyte_extracted_at > {{ instance_incremental_watermark('snapshot_extracted_at') }}
    )
    {% endif %}
)

SELECT
    a.insight_tenant_id AS insight_tenant_id,
    a.insight_source_id AS insight_source_id,
    a.project_key AS project_key,
    a.branch AS branch,
    a.analysis_id AS analysis_id,
    a.unique_key AS unique_key,
    a.analysis_date AS analysis_date,
    a.revision AS revision,
    coalesce(nullIf(s.snapshot_status, ''), 'missing') AS snapshot_status,
    s.reported_lines_to_cover AS reported_lines_to_cover,
    s.reported_uncovered_lines AS reported_uncovered_lines,
    s.reported_line_coverage_pct AS reported_line_coverage_pct,
    a.extracted_at AS _airbyte_extracted_at,
    ifNull(s._airbyte_extracted_at, toDateTime64(0, 3)) AS snapshot_extracted_at,
    toUInt64(toUnixTimestamp64Milli(a.extracted_at) + toUnixTimestamp64Milli(snapshot_extracted_at)) AS _version
FROM analyses AS a
LEFT JOIN {{ ref('sonarqube__snapshots') }} AS s FINAL USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
{% if is_incremental() %}
ORDER BY a.extracted_at DESC
LIMIT 1 BY a.unique_key
{% endif %}
