{{ config(materialized='ephemeral', tags=['sonarqube']) }}

SELECT
    {{ bronze_tenant('tenant') }} AS insight_tenant_id,
    source_id AS insight_source_id,
    newest
FROM (
    SELECT
        lower(ifNull(insight_tenant_id, '')) AS tenant,
        ifNull(insight_source_id, '') AS source_id,
        max(_airbyte_extracted_at) AS newest
    FROM {{ source('bronze_sonarqube', 'file_snapshots') }}
    GROUP BY tenant, source_id
)
