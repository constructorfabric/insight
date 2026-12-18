{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    query_settings=instance_query_settings({
        'max_threads': 4,
        'max_block_size': 8192,
        'min_insert_block_size_bytes': 67108864,
        'max_bytes_before_external_group_by': 500000000,
        'max_bytes_before_external_sort': 500000000,
    }),
    tags=['sonarqube']
) }}

WITH lines AS (
    SELECT
        {{ bronze_tenant('b.insight_tenant_id') }} AS insight_tenant_id,
        ifNull(b.insight_source_id, '') AS insight_source_id,
        ifNull(b.project_key, '') AS project_key,
        ifNull(b.branch, '') AS branch,
        b.analysis_id AS analysis_id,
        ifNull(b.file_key, '') AS file_key,
        b.unique_key AS unique_key,
        b.line_number AS line_number,
        b.metadata AS metadata
    FROM {{ source('bronze_sonarqube', 'file_snapshots') }} AS b {% if not is_incremental() %}FINAL{% endif %}
    {% if is_incremental() %}
    PREWHERE b._airbyte_extracted_at > {{ instance_incremental_watermark('_airbyte_extracted_at', ['b.insight_tenant_id', 'b.insight_source_id']) }}
    {% endif %}
    WHERE b.record_type = 'coverage' AND b.analysis_id != ''
    {% if is_incremental() %}
    ORDER BY b._airbyte_extracted_at DESC
    LIMIT 1 BY b.unique_key
    {% endif %}
),

files AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        branch,
        analysis_id,
        analysis_date,
        revision,
        file_key,
        file_path,
        _airbyte_extracted_at,
        _version
    FROM {{ ref('sonarqube__files') }} FINAL
    {% if is_incremental() %}
    WHERE _airbyte_extracted_at > {{ instance_incremental_watermark('_airbyte_extracted_at') }}
    {% endif %}
)

SELECT
    l.insight_tenant_id AS insight_tenant_id,
    l.insight_source_id AS insight_source_id,
    l.project_key AS project_key,
    l.branch AS branch,
    l.analysis_id AS analysis_id,
    l.unique_key AS unique_key,
    f.analysis_date AS analysis_date,
    f.revision AS revision,
    l.file_key AS file_key,
    f.file_path AS file_path,
    l.line_number AS line_number,
    JSONExtract(l.metadata, 'lineHits', 'Nullable(UInt64)') AS line_hits,
    JSONExtract(l.metadata, 'conditions', 'Nullable(UInt64)') AS conditions,
    JSONExtract(l.metadata, 'coveredConditions', 'Nullable(UInt64)') AS covered_conditions,
    nullIf(JSONExtractString(l.metadata, 'scmRevision'), '') AS scm_revision,
    f._airbyte_extracted_at AS _airbyte_extracted_at,
    f._version AS _version
FROM lines AS l
INNER JOIN files AS f USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id, file_key)
