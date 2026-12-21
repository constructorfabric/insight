{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    tags=['sonarqube']
) }}

SELECT
    insight_tenant_id,
    insight_source_id,
    unique_key,
    snapshot_extracted_at,
    toUInt8(0) AS attempts,
    toUInt64(0) AS _version
FROM {{ ref('sonarqube__snapshots') }}
WHERE false
