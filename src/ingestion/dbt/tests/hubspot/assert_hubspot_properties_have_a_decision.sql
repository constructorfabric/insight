{{ config(
    tags=['connector_quality', 'hubspot'],
    severity='warn',
    store_failures=true,
    meta={
        'title': 'HubSpot properties without a collect or ignore decision',
        'domain': 'crm',
        'category': 'coverage',
        'tier': 'error',
        'remediation': 'problem=unreviewed: the portal defines a property that is in no list of hubspot_property_selection, and the connector does not request it. Add it to collect or ignore in the connector settings ConfigMap of this source. problem=conflict: a property in collect holds money, and the connector does not request it. Move it to ignore.'
    }
) }}

-- INVARIANT: each sync reads every definition of an object type again. A property
-- that the newest sync of its object type did not return is gone from the portal,
-- and no later decision can change its stored status.
WITH latest AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        argMax(objectType, _airbyte_extracted_at) AS object_type,
        argMax(name, _airbyte_extracted_at)       AS property_name,
        argMax(selection, _airbyte_extracted_at)  AS selection,
        argMax(archived, _airbyte_extracted_at)   AS archived,
        argMax(
            JSONExtractInt(_airbyte_meta, 'sync_id'),
            _airbyte_extracted_at
        )                                         AS sync_id
    FROM {{ source('bronze_hubspot', 'property_definitions') }}
    GROUP BY insight_tenant_id, insight_source_id, unique_key
),

newest_syncs AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        objectType                                AS object_type,
        argMax(
            JSONExtractInt(_airbyte_meta, 'sync_id'),
            _airbyte_extracted_at
        )                                         AS sync_id
    FROM {{ source('bronze_hubspot', 'property_definitions') }}
    GROUP BY insight_tenant_id, insight_source_id, objectType
)

SELECT
    latest.selection         AS problem,
    latest.insight_tenant_id AS insight_tenant_id,
    latest.insight_source_id AS insight_source_id,
    latest.object_type       AS object_type,
    latest.property_name     AS property_name
FROM latest
INNER JOIN newest_syncs
    ON latest.insight_tenant_id = newest_syncs.insight_tenant_id
    AND latest.insight_source_id = newest_syncs.insight_source_id
    AND latest.object_type = newest_syncs.object_type
    AND latest.sync_id = newest_syncs.sync_id
WHERE latest.selection IN ('unreviewed', 'conflict')
  AND NOT coalesce(latest.archived, false)
