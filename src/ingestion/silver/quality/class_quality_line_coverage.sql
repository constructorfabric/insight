{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='silver',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    settings={'deduplicate_merge_projection_mode': 'rebuild'},
    pre_hook="{{ sonarqube_record_copy(ref('sonarqube__line_coverage')) }}",
    projections=sonarqube_silver_projections(),
    query_settings=instance_query_settings({
        'max_threads': 2,
        'max_block_size': 8192,
        'min_insert_block_size_bytes': 16777216,
        'min_insert_block_size_rows': 32768,
        'max_bytes_before_external_group_by': 500000000,
        'max_bytes_before_external_sort': 500000000,
    }),
    tags=['silver']
) }}

{% set feeder = sonarqube_feeder(ref('sonarqube__line_coverage')) %}

SELECT
    insight_tenant_id,
    insight_source_id,
    project_key,
    branch,
    analysis_id,
    unique_key,
    analysis_date,
    revision,
    file_key,
    file_path,
    line_number,
    line_hits,
    conditions,
    covered_conditions,
    scm_revision,
    _version,
    toUInt64(toUnixTimestamp64Micro(now64(6))) AS _copied_at
FROM {{ without_removed_instances(feeder ~ ' FINAL', ['sonarqube']) }}
{{ sonarqube_silver_batch(feeder) }}
