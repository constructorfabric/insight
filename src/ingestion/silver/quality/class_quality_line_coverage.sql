{{ config(
    materialized='table',
    schema='silver',
    engine=insight_engine('ReplacingMergeTree'),
    order_by=['unique_key'],
    query_settings=instance_query_settings({'min_insert_block_size_bytes': 67108864}),
    tags=['silver']
) }}
-- depends_on: {{ ref('sonarqube__line_coverage') }}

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
    scm_revision
FROM (
    {{ union_by_tag('silver:class_quality_line_coverage', none) }}
) AS candidates
