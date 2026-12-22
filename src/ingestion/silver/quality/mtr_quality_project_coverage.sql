{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='silver',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    settings={'deduplicate_merge_projection_mode': 'rebuild'},
    pre_hook="{{ sonarqube_record_copy(ref('class_quality_analyses')) }}",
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

SELECT
    a.insight_tenant_id,
    a.insight_source_id,
    a.project_key,
    a.branch,
    a.analysis_id,
    a.unique_key,
    a.analysis_date,
    a.revision,
    a.snapshot_status,
    a.reported_lines_to_cover,
    a.reported_uncovered_lines,
    a.reported_line_coverage_pct,
    a.reported_lines_to_cover AS lines_to_cover,
    if(
        a.reported_lines_to_cover >= a.reported_uncovered_lines,
        a.reported_lines_to_cover - a.reported_uncovered_lines,
        NULL
    ) AS covered_lines,
    a.reported_uncovered_lines AS uncovered_lines,
    a.reported_line_coverage_pct AS line_coverage_pct,
    a._version,
    toUInt64(toUnixTimestamp64Micro(now64(6))) AS _copied_at
FROM {{ without_removed_instances(ref('class_quality_analyses') ~ ' FINAL', ['sonarqube']) }} AS a
{{ sonarqube_silver_batch(ref('class_quality_analyses')) }}
