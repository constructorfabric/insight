{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    tags=['sonarqube']
) }}

-- depends_on: {{ source('bronze_sonarqube', 'file_snapshots') }}

SELECT
    '' AS insight_tenant_id,
    '' AS insight_source_id,
    '' AS unique_key,
    toDateTime64(0, 3) AS snapshot_extracted_at,
    toUInt8(0) AS attempts,
    toUInt64(0) AS _version,
    '' AS project_key,
    '' AS branch,
    '' AS analysis_id,
    '' AS model_name,
    '' AS phase,
    toUInt8(0) AS solo,
    '' AS run_id,
    toDateTime64(0, 3) AS first_at,
    toUInt64(0) AS input_version,
    toUInt64(0) AS table_rows,
    '' AS table_id
WHERE false
