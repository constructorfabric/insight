{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='silver',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    settings={'deduplicate_merge_projection_mode': 'rebuild'},
    pre_hook="{{ sonarqube_record_copy(ref('class_quality_files')) }}",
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
    f.insight_tenant_id,
    f.insight_source_id,
    f.project_key,
    f.branch,
    f.analysis_id,
    f.unique_key,
    f.analysis_date,
    f.revision,
    f.file_key,
    f.file_path,
    f.reported_lines_to_cover,
    f.reported_uncovered_lines,
    f.reported_line_coverage_pct,
    f.reported_lines_to_cover AS lines_to_cover,
    if(
        f.reported_lines_to_cover >= f.reported_uncovered_lines,
        f.reported_lines_to_cover - f.reported_uncovered_lines,
        NULL
    ) AS covered_lines,
    f.reported_uncovered_lines AS uncovered_lines,
    f.reported_line_coverage_pct AS line_coverage_pct,
    f._version,
    toUInt64(toUnixTimestamp64Micro(now64(6))) AS _copied_at
FROM {{ without_removed_instances(ref('class_quality_files') ~ ' FINAL', ['sonarqube']) }} AS f
{{ sonarqube_silver_batch(ref('class_quality_files')) }}
