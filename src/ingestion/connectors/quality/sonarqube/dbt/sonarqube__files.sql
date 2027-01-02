{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    indexes=[{'name': 'sq_extracted', 'definition': '_airbyte_extracted_at TYPE minmax GRANULARITY 1'}],
    post_hook="{{ sonarqube_drain() }}",
    query_settings=instance_query_settings({
        'max_threads': 2,
        'max_block_size': 8192,
        'aggregation_memory_efficient_merge_threads': 1,
        'max_bytes_before_external_group_by': 500000000,
        'max_bytes_before_external_sort': 500000000,
    }),
    tags=['sonarqube', 'silver_batch_feeder:class_quality_files']
) }}

WITH scope AS (
    {{ sonarqube_scope() }}
),

batch AS (
    SELECT
        {{ bronze_tenant('b.insight_tenant_id') }} AS insight_tenant_id,
        ifNull(b.insight_source_id, '') AS insight_source_id,
        ifNull(b.project_key, '') AS project_key,
        ifNull(b.branch, '') AS branch,
        b.analysis_id AS analysis_id,
        b._airbyte_extracted_at AS extracted_at,
        ifNull(b.file_key, '') AS file_key,
        b.unique_key AS unique_key,
        b.record_type AS record_type,
        JSONExtractString(b.metadata, 'path') AS path,
        JSONExtractString(b.metadata, 'qualifier') AS qualifier,
        JSONExtractString(b.metadata, 'metric') AS metric,
        JSONExtractString(b.metadata, 'value') AS metric_value
    FROM {{ source('bronze_sonarqube', 'file_snapshots') }} AS b
    PREWHERE {{ sonarqube_bronze_window() }}
    WHERE b.analysis_id != '' AND b.file_key != '' AND b.record_type IN ('component', 'measure')
),

records AS (
    SELECT
        b.unique_key AS unique_key,
        argMax(tuple(
            b.insight_tenant_id,
            b.insight_source_id,
            b.project_key,
            b.branch,
            b.analysis_id,
            b.file_key,
            b.record_type,
            b.path,
            b.qualifier,
            b.metric,
            b.metric_value
        ), b.extracted_at) AS payload,
        payload.1 AS insight_tenant_id,
        payload.2 AS insight_source_id,
        payload.3 AS project_key,
        payload.4 AS branch,
        payload.5 AS analysis_id,
        payload.6 AS file_key,
        payload.7 AS record_type,
        payload.8 AS path,
        payload.9 AS qualifier,
        payload.10 AS metric,
        payload.11 AS metric_value
    FROM batch AS b
    INNER JOIN scope AS w USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
    WHERE b.extracted_at BETWEEN w.first_at AND w.snapshot_extracted_at
    GROUP BY unique_key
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
),

coverage AS (
    {{ sonarqube_coverage() }}
),

states AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        branch,
        analysis_id,
        file_key,
        {{ sonarqube_hash() }} AS digest,
        count() AS size
    FROM coverage
    GROUP BY insight_tenant_id, insight_source_id, project_key, branch, analysis_id, file_key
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
    if(ifNull(h.size, 0) = 0, hex(sipHash128('[]')), assumeNotNull(h.digest)) AS content_hash,
    toNullable(ifNull(h.size, toUInt64(0))) AS line_count,
    c.reported_lines_to_cover AS reported_lines_to_cover,
    c.reported_uncovered_lines AS reported_uncovered_lines,
    c.reported_line_coverage_pct AS reported_line_coverage_pct,
    s.snapshot_extracted_at AS _airbyte_extracted_at,
    toUInt64(toUnixTimestamp64Micro(now64(6))) AS _version
FROM components AS c
INNER JOIN {{ ref('sonarqube__snapshots') }} AS s FINAL USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
LEFT JOIN states AS h USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id, file_key)
WHERE s.snapshot_status = 'complete'
    AND (s.insight_tenant_id, s.insight_source_id, s.project_key, s.branch, s.analysis_id, s.snapshot_extracted_at) IN (
        SELECT insight_tenant_id, insight_source_id, project_key, branch, analysis_id, snapshot_extracted_at FROM scope
    )
