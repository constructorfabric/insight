{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    pre_hook=[
        "{% if execute and not run_query(\"SELECT 1 FROM system.tables WHERE database='bronze_sonarqube' AND name='file_snapshots' AND position(create_table_query, 'INDEX sq_extracted ') > 0\").rows %}
        ALTER TABLE {{ source('bronze_sonarqube', 'file_snapshots') }}
            ADD INDEX IF NOT EXISTS sq_extracted _airbyte_extracted_at TYPE minmax GRANULARITY 1,
            MATERIALIZE INDEX sq_extracted
        {% endif %}"
    ],
    post_hook="{{ sonarqube_drain() }}",
    query_settings=instance_query_settings({
        'max_threads': 2,
        'max_block_size': 8192,
        'aggregation_memory_efficient_merge_threads': 1,
        'max_bytes_before_external_group_by': 500000000,
        'max_bytes_before_external_sort': 500000000,
    }),
    tags=['sonarqube']
) }}

{% set snapshot_key = "concat(insight_tenant_id, '-', insight_source_id, '-', toJSONString([project_key, branch, assumeNotNull(analysis_id)]))" %}
{% set snapshot_columns = [
    'analysis_date', 'revision', 'snapshot_status', 'actual_records', 'expected_files', 'first_file_at', 'expected_lines', 'first_line_at', 'snapshot_extracted_at', 'expected_records',
    'reported_lines_to_cover', 'reported_uncovered_lines', 'reported_line_coverage_pct'
] %}

WITH scope AS (
    {{ sonarqube_scope() }}
),

{% if is_incremental() %}
previous AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        branch,
        analysis_id,
        unique_key,
        {{ snapshot_columns | join(', ') }}
    FROM {{ this }} FINAL
    WHERE snapshot_status = 'complete'
        AND unique_key IN (SELECT {{ snapshot_key }} FROM scope)
),
{% endif %}

batch AS (
    SELECT
        {{ bronze_tenant('b.insight_tenant_id') }} AS insight_tenant_id,
        ifNull(b.insight_source_id, '') AS insight_source_id,
        ifNull(b.project_key, '') AS project_key,
        ifNull(b.branch, '') AS branch,
        b.analysis_id AS analysis_id,
        b.record_type AS record_type,
        b.revision AS revision,
        b._airbyte_extracted_at AS extracted_at,
        if(b.record_type = 'component', JSONExtractString(b.metadata, 'qualifier'), NULL) AS qualifier,
        if(b.record_type = 'complete', b.metadata, NULL) AS marker,
        if(b.file_key = '' AND b.record_type = 'measure', JSONExtractString(b.metadata, 'metric'), NULL) AS metric,
        if(b.file_key = '' AND b.record_type = 'measure', JSONExtractString(b.metadata, 'value'), NULL) AS metric_value
    FROM {{ source('bronze_sonarqube', 'file_snapshots') }} AS b FINAL
    PREWHERE {{ sonarqube_bronze_window() }}
    WHERE b.analysis_id != ''
),

records AS (
    SELECT
        b.insight_tenant_id AS insight_tenant_id,
        b.insight_source_id AS insight_source_id,
        b.project_key AS project_key,
        b.branch AS branch,
        b.analysis_id AS analysis_id,
        b.extracted_at AS latest,
        b.record_type AS record_type,
        b.revision AS revision,
        b.qualifier AS qualifier,
        b.marker AS marker,
        b.metric AS metric,
        b.metric_value AS metric_value,
        {% if is_incremental() %}
        ifNull(p.snapshot_status != 'complete' OR b.extracted_at > p.snapshot_extracted_at, true) AS in_window
        {% else %}
        true AS in_window
        {% endif %}
    FROM batch AS b
    INNER JOIN scope AS w USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
    {% if is_incremental() %}
    LEFT JOIN previous AS p USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
    {% endif %}
    WHERE b.extracted_at BETWEEN w.first_at AND w.snapshot_extracted_at
),

summaries AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        branch,
        analysis_id,
        {{ snapshot_key }} AS unique_key,
        {{ sonarqube_read_signature('latest', 'record_type') }} AS read_signature,
        max(latest) AS _airbyte_extracted_at,
        countIf(in_window AND record_type NOT IN ('complete', 'incomplete', 'unavailable')) AS actual_records,
        countIf(in_window AND record_type = 'component' AND qualifier IN ('FIL', 'UTS')) AS expected_files,
        minIf(latest, in_window AND record_type IN ('component', 'measure')) AS first_file_at,
        countIf(in_window AND record_type = 'coverage') AS expected_lines,
        minIf(latest, in_window AND record_type = 'coverage') AS first_line_at,
        max(latest) AS snapshot_extracted_at,
        maxIf(JSONExtract(marker, 'records', 'Nullable(UInt64)'), in_window) AS expected_records,
        if(actual_records = expected_records, 'complete', 'incomplete') AS snapshot_status,
        maxIf(parseDateTime64BestEffortOrNull(JSONExtractString(marker, 'date'), 3, 'UTC'), in_window) AS analysis_date,
        nullIf(argMaxIf(revision, (record_type = 'complete', latest), in_window), '') AS revision,
        if(snapshot_status = 'complete',
           maxIf(toUInt64OrNull(metric_value), in_window AND metric = 'lines_to_cover'), NULL) AS reported_lines_to_cover,
        if(snapshot_status = 'complete',
           maxIf(toUInt64OrNull(metric_value), in_window AND metric = 'uncovered_lines'), NULL) AS reported_uncovered_lines,
        if(snapshot_status = 'complete',
           maxIf(toFloat64OrNull(metric_value), in_window AND metric = 'line_coverage'), NULL) AS reported_line_coverage_pct
    FROM records
    GROUP BY insight_tenant_id, insight_source_id, project_key, branch, analysis_id
    HAVING countIf(in_window) > 0
)

SELECT
    s.insight_tenant_id AS insight_tenant_id,
    s.insight_source_id AS insight_source_id,
    s.project_key AS project_key,
    s.branch AS branch,
    s.analysis_id AS analysis_id,
    s.unique_key AS unique_key,
    {% for column in snapshot_columns %}
    {% if is_incremental() %}
    if(p.snapshot_status = 'complete', p.{{ column }}, s.{{ column }}) AS {{ column }},
    {% else %}
    s.{{ column }} AS {{ column }},
    {% endif %}
    {% endfor %}
    s._airbyte_extracted_at AS _airbyte_extracted_at,
    s._airbyte_extracted_at AS batch_watermark,
    toUInt64(toUnixTimestamp64Milli(s._airbyte_extracted_at)) AS _version,
    s.read_signature AS read_signature
FROM summaries AS s
{% if is_incremental() %}
LEFT JOIN previous AS p ON s.unique_key = p.unique_key AND s.snapshot_status = 'incomplete'
{% endif %}
