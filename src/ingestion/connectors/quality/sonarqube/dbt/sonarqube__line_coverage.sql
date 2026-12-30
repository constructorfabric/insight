{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    indexes=[{'name': 'sq_state', 'definition': 'content_hash TYPE set(0) GRANULARITY 1'}],
    post_hook="{{ sonarqube_drain() }}",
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

-- depends_on: {{ ref('sonarqube__snapshots') }}

WITH scope AS (
    {{ sonarqube_scope() }}
),

{{ sonarqube_writers() }},

coverage AS (
    {{ sonarqube_coverage(writers=true) }}
)

SELECT
    insight_tenant_id,
    insight_source_id,
    project_key,
    branch,
    analysis_id,
    ifNull(legacy_key, {{ sonarqube_line_key('line_number') }}) AS unique_key,
    analysis_date,
    revision,
    file_key,
    file_path,
    content_hash,
    line_number,
    line_hits,
    conditions,
    covered_conditions,
    scm_revision,
    extracted AS _airbyte_extracted_at,
    toUInt64(toUnixTimestamp64Micro(now64(6))) AS _version
FROM coverage
