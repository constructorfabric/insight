-- Build-integrity check (untagged → error severity under `dbt build`).
-- One row per (tenant, key, account, day, tool): a second row would count the
-- day twice in active_day.
SELECT
    insight_tenant_id,
    entity_id,
    row_account_source_type,
    row_account_source_id,
    row_account_id,
    metric_date,
    tool_value,
    count() AS row_count
FROM {{ ref('collab_deliberate_activity') }}
GROUP BY insight_tenant_id, entity_id, row_account_source_type, row_account_source_id, row_account_id, metric_date, tool_value
HAVING count() > 1
