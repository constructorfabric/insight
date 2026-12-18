{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    pre_hook=[
        "{% if execute and not run_query(\"SELECT 1 FROM system.data_skipping_indices WHERE database='bronze_sonarqube' AND table='file_snapshots' AND name='sq_extracted'\").rows %}
        ALTER TABLE {{ source('bronze_sonarqube', 'file_snapshots') }}
            MODIFY SETTING deduplicate_merge_projection_mode = 'rebuild', lightweight_mutation_projection_mode = 'rebuild'
        {% endif %}",
        "{% if execute and not run_query(\"SELECT 1 FROM system.data_skipping_indices WHERE database='bronze_sonarqube' AND table='file_snapshots' AND name='sq_extracted'\").rows %}
        ALTER TABLE {{ source('bronze_sonarqube', 'file_snapshots') }}
            ADD INDEX IF NOT EXISTS sq_extracted _airbyte_extracted_at TYPE minmax GRANULARITY 1,
            ADD PROJECTION IF NOT EXISTS sq_instances (
                SELECT lower(ifNull(insight_tenant_id, '')) AS tenant, ifNull(insight_source_id, '') AS source_id,
                       max(_airbyte_extracted_at) GROUP BY tenant, source_id
            ),
            MATERIALIZE INDEX sq_extracted,
            MATERIALIZE PROJECTION sq_instances
        {% endif %}"
    ],
    query_settings=instance_query_settings({
        'max_threads': 2,
        'max_block_size': 8192,
        'aggregation_memory_efficient_merge_threads': 1,
        'max_bytes_before_external_group_by': 500000000,
        'max_bytes_before_external_sort': 500000000,
    }),
    tags=['sonarqube']
) }}

{% set instances = ref('sonarqube__instances') %}

WITH batch AS (
    SELECT
        {{ bronze_tenant('b.insight_tenant_id') }} AS insight_tenant_id,
        ifNull(b.insight_source_id, '') AS insight_source_id,
        ifNull(b.project_key, '') AS project_key,
        ifNull(b.branch, '') AS branch,
        b.analysis_id AS analysis_id,
        b.unique_key AS unique_key,
        b.record_type AS record_type,
        b.revision AS revision,
        b._airbyte_extracted_at AS extracted_at,
        if(b.record_type = 'complete', b.metadata, NULL) AS marker,
        if(b.file_key = '' AND b.record_type = 'measure', JSONExtractString(b.metadata, 'metric'), NULL) AS metric,
        if(b.file_key = '' AND b.record_type = 'measure', JSONExtractString(b.metadata, 'value'), NULL) AS metric_value
    FROM {{ source('bronze_sonarqube', 'file_snapshots') }} AS b {% if not is_incremental() %}FINAL{% endif %}
    {% if is_incremental() %}
    PREWHERE b._airbyte_extracted_at > (
        SELECT min({{ instance_incremental_watermark('_airbyte_extracted_at') }})
        FROM {{ instances }}
    )
    AND b._airbyte_extracted_at > {{ instance_incremental_watermark('_airbyte_extracted_at', ['b.insight_tenant_id', 'b.insight_source_id']) }}
    {% endif %}
    WHERE b.analysis_id != ''
),

records AS (
    SELECT
        unique_key,
        {% if is_incremental() %}
        max(b.extracted_at) AS latest,
        argMax(tuple(
            b.insight_tenant_id,
            b.insight_source_id,
            b.project_key,
            b.branch,
            b.analysis_id,
            b.record_type,
            b.revision,
            b.marker,
            b.metric,
            b.metric_value
        ), b.extracted_at) AS payload,
        payload.1 AS insight_tenant_id,
        payload.2 AS insight_source_id,
        payload.3 AS project_key,
        payload.4 AS branch,
        payload.5 AS analysis_id,
        payload.6 AS record_type,
        payload.7 AS revision,
        payload.8 AS marker,
        payload.9 AS metric,
        payload.10 AS metric_value
    FROM batch AS b
    GROUP BY unique_key
        {% else %}
        extracted_at AS latest,
        insight_tenant_id,
        insight_source_id,
        project_key,
        branch,
        analysis_id,
        record_type,
        revision,
        marker,
        metric,
        metric_value
    FROM batch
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
        max(latest) AS _airbyte_extracted_at,
        countIf(record_type NOT IN ('complete', 'incomplete', 'unavailable')) AS actual_records,
        max(JSONExtract(marker, 'records', 'Nullable(UInt64)')) AS expected_records,
        if(actual_records = expected_records, 'complete', 'incomplete') AS snapshot_status,
        max(parseDateTime64BestEffortOrNull(JSONExtractString(marker, 'date'), 3, 'UTC')) AS analysis_date,
        nullIf(argMax(revision, (record_type = 'complete', latest)), '') AS revision,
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
        'analysis_date', 'revision', 'snapshot_status', 'actual_records', 'expected_records',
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
