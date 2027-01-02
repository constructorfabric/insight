{{ config(materialized='view', schema='staging', tags=['youtrack', 'staging']) }}

-- INVARIANT: one aggregation state per value, not a window: every snapshot of every value is a Bronze row.
WITH observations AS (
    SELECT {{ bronze_tenant() }} AS insight_tenant_id, coalesce(insight_source_id, '') AS insight_source_id,
        coalesce(field_id, '') AS field_id,
        coalesce(field_type_id, '') AS field_type,
        JSONExtractRaw({{ youtrack_json('values_json') }}, 'value') AS value,
        JSONExtractString(value, 'id') AS value_id, JSONExtractString(value, 'name') AS value_name,
        toDateTime64(_airbyte_extracted_at, 3) AS observed_at
    FROM {{ source('bronze_youtrack', 'youtrack_field_values') }} FINAL
), latest AS (
    SELECT insight_tenant_id, insight_source_id, field_id, value_id,
        argMax((field_type, value, value_name, observed_at), observed_at) AS observation
    FROM observations
    GROUP BY insight_tenant_id, insight_source_id, field_id, value_id
)
SELECT insight_tenant_id, insight_source_id, field_id,
    observation.1 AS field_type,
    observation.2 AS value,
    value_id,
    observation.3 AS value_name,
    observation.4 AS observed_at
FROM latest
