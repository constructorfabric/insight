{{ config(
    tags=['data_quality'],
    severity='warn',
    store_failures=true,
    meta={
        'title': 'Every open status has a status_kind decision',
        'domain': 'task',
        'category': 'coverage',
        'tier': 'warn',
        'remediation': 'Issues entered an open status that has no status_kind decision, on a source that has at least one. A move from verification to this status counts as a return to work. Add the row to environments/<env>/clickhouse/field-value-map/: verification for a status that waits for a check, an approval or a release, cancelled for one that ends an issue with no finished work, unknown for all others. The loader skips a status with a retracted row: insert its new decision directly in ClickHouse.'
    }
) }}
-- A source default does not count as a decision: it gives each new status the
-- same kind.
WITH
decided AS (
    {{ field_value_map_decisions('status_kind') }}
)
SELECT
    insight_tenant_id,
    insight_source_id,
    data_source,
    status_id,
    any(status_name)    AS status_name,
    uniqExact(issue_id) AS issues,
    max(entered_at)     AS last_entered_at
FROM {{ ref('task_status_entries') }}
WHERE ifNull(toString(status_category), '') != 'done'
  AND (insight_tenant_id, insight_source_id) IN (SELECT insight_tenant_id, insight_source_id FROM decided)
  AND (insight_tenant_id, insight_source_id, status_id) NOT IN (
        SELECT insight_tenant_id, insight_source_id, source_key FROM decided)
GROUP BY insight_tenant_id, insight_source_id, data_source, status_id
