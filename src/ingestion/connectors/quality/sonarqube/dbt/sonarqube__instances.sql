{{ config(materialized='ephemeral', tags=['sonarqube']) }}

SELECT
    insight_tenant_id,
    insight_source_id
FROM {{ ref('sonarqube__snapshots') }}
GROUP BY insight_tenant_id, insight_source_id
