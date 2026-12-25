SELECT
    insight_tenant_id,
    insight_source_id,
    issue_id,
    stage,
    outcome_at,
    count() AS row_count
FROM {{ ref('task_issue_outcomes') }}
GROUP BY insight_tenant_id, insight_source_id, issue_id, stage, outcome_at
HAVING count() > 1
