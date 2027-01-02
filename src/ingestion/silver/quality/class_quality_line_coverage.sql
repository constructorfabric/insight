{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='silver',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    indexes=[{'name': 'sq_state', 'definition': 'content_hash TYPE set(0) GRANULARITY 1'}],
    pre_hook="{{ sonarqube_reset_files() }}",
    post_hook="{{ sonarqube_drain(ref('sonarqube__line_coverage')) }}",
    query_settings=instance_query_settings({
        'max_threads': 1,
        'max_block_size': 8192,
        'min_insert_block_size_bytes': 16777216,
        'min_insert_block_size_rows': 32768,
        'max_bytes_before_external_group_by': 500000000,
        'max_bytes_before_external_sort': 500000000,
    }),
    tags=['silver']
) }}

{% set feeder = sonarqube_feeder(ref('sonarqube__line_coverage')) %}

-- depends_on: {{ ref('sonarqube__snapshots') }}
-- depends_on: {{ ref('sonarqube__analyses') }}

WITH scope AS (
    {{ sonarqube_scope() }}
),

{{ sonarqube_writers() }}

SELECT
    w.insight_tenant_id AS insight_tenant_id,
    w.insight_source_id AS insight_source_id,
    w.project_key AS project_key,
    w.branch AS branch,
    w.analysis_id AS analysis_id,
    l.unique_key AS unique_key,
    w.analysis_date AS analysis_date,
    w.revision AS revision,
    w.file_key AS file_key,
    w.file_path AS file_path,
    w.content_hash AS content_hash,
    l.line_number AS line_number,
    l.line_hits AS line_hits,
    l.conditions AS conditions,
    l.covered_conditions AS covered_conditions,
    l.scm_revision AS scm_revision,
    l._version AS _version,
    toUInt64(toUnixTimestamp64Micro(now64(6))) AS _copied_at
FROM (
    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        branch,
        file_key,
        content_hash,
        unique_key,
        line_number,
        line_hits,
        conditions,
        covered_conditions,
        scm_revision,
        _version
    FROM {{ feeder }} FINAL
    PREWHERE {{ sonarqube_line_filter() }}
) AS l
INNER JOIN {{ without_removed_instances('writers', ['sonarqube']) }} AS w
    USING (insight_tenant_id, insight_source_id, project_key, branch, file_key, content_hash)
