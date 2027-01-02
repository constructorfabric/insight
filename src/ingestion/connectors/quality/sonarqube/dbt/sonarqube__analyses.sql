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
    tags=['sonarqube', 'silver_batch_feeder:class_quality_analyses']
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
    FROM {{ source('bronze_sonarqube', 'project_data') }} AS b FINAL
    WHERE b.record_type = 'analysis' AND b.analysis_id != ''
    {% if is_incremental() %}
        AND (b.unique_key, b._airbyte_extracted_at) NOT IN (
            SELECT unique_key, _airbyte_extracted_at FROM {{ this }} FINAL
        )

    UNION ALL

    SELECT
        h.insight_tenant_id,
        h.insight_source_id,
        h.project_key,
        h.branch,
        h.analysis_id,
        h.unique_key,
        h.analysis_date,
        h.revision,
        h._airbyte_extracted_at AS extracted_at
    FROM {{ this }} AS h FINAL
    -- WORKAROUND: with join_use_nulls=1, ClickHouse rejects an outer or SEMI JOIN ON term that compares both sides.
    -- INVARIANT: sonarqube__snapshots holds one row per key, so this INNER JOIN returns each analysis once.
    INNER JOIN {{ ref('sonarqube__snapshots') }} AS s FINAL
        ON h.insight_tenant_id = s.insight_tenant_id
        AND h.insight_source_id = s.insight_source_id
        AND h.project_key = s.project_key
        AND h.branch = s.branch
        AND h.analysis_id = s.analysis_id
    WHERE h.snapshot_extracted_at < s._airbyte_extracted_at
        OR (h.snapshot_status != 'complete' AND s.snapshot_status = 'complete')
        OR ifNull(h.reported_lines_to_cover != s.reported_lines_to_cover, isNull(h.reported_lines_to_cover) != isNull(s.reported_lines_to_cover))
        OR ifNull(h.reported_uncovered_lines != s.reported_uncovered_lines, isNull(h.reported_uncovered_lines) != isNull(s.reported_uncovered_lines))
        OR ifNull(h.reported_line_coverage_pct != s.reported_line_coverage_pct, isNull(h.reported_line_coverage_pct) != isNull(s.reported_line_coverage_pct))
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
    toUInt64(toUnixTimestamp64Micro(now64(6))) AS _version
FROM analyses AS a
LEFT JOIN {{ ref('sonarqube__snapshots') }} AS s FINAL USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
{% if is_incremental() %}
ORDER BY a.extracted_at DESC
LIMIT 1 BY a.unique_key
{% endif %}
