{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='silver',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    post_hook="{{ sonarqube_drain(ref('class_quality_files')) }}",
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

WITH scope AS (
    {{ sonarqube_scope() }}
)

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
FROM {{ ref('class_quality_files') }} AS f FINAL
WHERE (insight_tenant_id, insight_source_id, project_key, branch, analysis_id, _version) IN (
    SELECT insight_tenant_id, insight_source_id, project_key, branch, analysis_id, input_version FROM scope
)
    AND {{ sonarqube_file_filter() }}
