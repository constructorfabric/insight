{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='silver',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    post_hook="{{ sonarqube_drain(ref('sonarqube__files')) }}",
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

{% set feeder = sonarqube_feeder(ref('sonarqube__files')) %}

-- depends_on: {{ ref('class_quality_line_coverage') }}
-- depends_on: {{ ref('sonarqube__snapshots') }}

WITH scope AS (
    {{ sonarqube_scope() }}
)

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
    content_hash,
    line_count,
    reported_lines_to_cover,
    reported_uncovered_lines,
    reported_line_coverage_pct,
    _version,
    toUInt64(toUnixTimestamp64Micro(now64(6))) AS _copied_at
FROM {{ without_removed_instances(feeder ~ ' FINAL', ['sonarqube']) }}
WHERE (insight_tenant_id, insight_source_id, project_key, branch, analysis_id, _version) IN (
    SELECT insight_tenant_id, insight_source_id, project_key, branch, analysis_id, input_version FROM scope
)
    AND {{ sonarqube_file_filter() }}
