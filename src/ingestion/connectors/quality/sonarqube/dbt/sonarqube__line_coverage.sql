{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    settings={'deduplicate_merge_projection_mode': 'rebuild'},
    pre_hook=["{{ sonarqube_add_ranges() }}", "{{ sonarqube_start_attempt('line') }}"],
    projections=[{
        'name': 'sq_line_counts',
        'query': 'SELECT insight_tenant_id, insight_source_id, project_key, branch, analysis_id, _airbyte_extracted_at, _version, count() '
                 ~ 'GROUP BY insight_tenant_id, insight_source_id, project_key, branch, analysis_id, _airbyte_extracted_at, _version'
    }, {'name': 'sq_ranges', 'query': sonarqube_ranges()}],
    query_settings=instance_query_settings({
        'max_block_size': 8192,
        'min_insert_block_size_bytes': 16777216,
        'min_insert_block_size_rows': 32768,
        'max_threads': 1,
        'aggregation_memory_efficient_merge_threads': 1,
        'max_bytes_before_external_group_by': 500000000,
        'max_bytes_before_external_sort': 500000000,
    }),
    tags=['sonarqube', 'silver_batch_feeder:class_quality_line_coverage']
) }}

{% set batch_rows = sonarqube_batch('line') %}

WITH batch AS (
    SELECT
        {{ bronze_tenant('b.insight_tenant_id') }} AS insight_tenant_id,
        ifNull(b.insight_source_id, '') AS insight_source_id,
        ifNull(b.project_key, '') AS project_key,
        ifNull(b.branch, '') AS branch,
        b.analysis_id AS analysis_id,
        b._airbyte_extracted_at AS extracted_at,
        ifNull(b.file_key, '') AS file_key,
        b.unique_key AS unique_key,
        b.line_number AS line_number,
        b.metadata AS metadata
    FROM {{ source('bronze_sonarqube', 'file_snapshots') }} AS b {% if not is_incremental() %}FINAL{% endif %}
    {% if is_incremental() %}
    PREWHERE {{ sonarqube_windows(batch_rows) }}
        AND (
            {{ bronze_tenant('b.insight_tenant_id') }},
            ifNull(b.insight_source_id, ''),
            ifNull(b.project_key, ''),
            ifNull(b.branch, ''),
            b.analysis_id
        ) IN (
            {{ sonarqube_keys(batch_rows) }}
        )
    {% endif %}
    WHERE b.record_type = 'coverage' AND b.analysis_id != ''
),

lines AS (
    SELECT
        unique_key,
        {% if is_incremental() %}
        argMax(tuple(
            b.insight_tenant_id,
            b.insight_source_id,
            b.project_key,
            b.branch,
            b.analysis_id,
            b.file_key,
            b.line_number,
            b.metadata
        ), b.extracted_at) AS payload,
        payload.1 AS insight_tenant_id,
        payload.2 AS insight_source_id,
        payload.3 AS project_key,
        payload.4 AS branch,
        payload.5 AS analysis_id,
        payload.6 AS file_key,
        payload.7 AS line_number,
        payload.8 AS metadata
    FROM batch AS b
    GROUP BY unique_key
        {% else %}
        insight_tenant_id,
        insight_source_id,
        project_key,
        branch,
        analysis_id,
        file_key,
        line_number,
        metadata
    FROM batch
        {% endif %}
),

files AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        branch,
        analysis_id,
        file_key,
        argMax(tuple(analysis_date, revision, file_path), _version) AS details,
        max(_airbyte_extracted_at) AS extracted
    FROM {{ ref('sonarqube__files') }}
    {% if is_incremental() %}
    PREWHERE _airbyte_extracted_at IN (
        {% for row in batch_rows %}
        fromUnixTimestamp64Milli({{ row[6] | int }}){% if not loop.last %},{% endif %}
        {% else %}
        NULL
        {% endfor %}
    )
    AND (insight_tenant_id, insight_source_id, project_key, branch, analysis_id, _airbyte_extracted_at) IN (
        {% for row in batch_rows %}
        ({% for field in row[:5] %}unhex('{{ field }}'), {% endfor %}fromUnixTimestamp64Milli({{ row[6] | int }})){% if not loop.last %},{% endif %}
        {% else %}
        ('', '', '', '', '', toDateTime64(0, 3))
        {% endfor %}
    )
    {% endif %}
    GROUP BY insight_tenant_id, insight_source_id, project_key, branch, analysis_id, file_key
)

SELECT
    l.insight_tenant_id AS insight_tenant_id,
    l.insight_source_id AS insight_source_id,
    l.project_key AS project_key,
    l.branch AS branch,
    l.analysis_id AS analysis_id,
    l.unique_key AS unique_key,
    f.details.1 AS analysis_date,
    f.details.2 AS revision,
    l.file_key AS file_key,
    f.details.3 AS file_path,
    l.line_number AS line_number,
    JSONExtract(l.metadata, 'lineHits', 'Nullable(UInt64)') AS line_hits,
    JSONExtract(l.metadata, 'conditions', 'Nullable(UInt64)') AS conditions,
    JSONExtract(l.metadata, 'coveredConditions', 'Nullable(UInt64)') AS covered_conditions,
    nullIf(JSONExtractString(l.metadata, 'scmRevision'), '') AS scm_revision,
    f.extracted AS _airbyte_extracted_at,
    toUInt64(toUnixTimestamp64Micro(now64(6))) AS _version
FROM lines AS l
INNER JOIN files AS f USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id, file_key)
