SELECT
    insight_tenant_id,
    insight_source_id,
    issue_id,
    event_order,
    count() AS row_count
FROM {{ ref('task_status_entries') }}
GROUP BY insight_tenant_id, insight_source_id, issue_id, event_order
HAVING count() > 1
