{{ config(
    materialized='view',
    alias='jira__task_users',
    schema='staging',
    tags=['jira', 'staging', 'silver:class_task_users']
) }}

-- Bronze `jira_user` is MergeTree (full_refresh + overwrite),
-- so a view over it is always current.

SELECT
    u.unique_key                                AS unique_key,
    {{ bronze_tenant('u.insight_tenant_id') }}                                 AS insight_tenant_id,
    u.insight_source_id                                 AS insight_source_id,
    CAST('jira' AS String)                      AS data_source,
    u.account_id                                AS user_id,
    u.email                                     AS email,
    u.display_name                              AS display_name,
    CAST(NULL AS Nullable(String))              AS username,
    u.account_type                              AS account_type,
    -- Same reason as `archived` in jira__task_projects: `u.active` is `Nullable(Bool)`.
    CAST(u.active AS Nullable(UInt8))           AS is_active,
    toDateTime64(u._airbyte_extracted_at, 3)    AS collected_at,
    toUnixTimestamp64Milli(u._airbyte_extracted_at) AS _version
FROM {{ source('bronze_jira', 'jira_user') }} u
