{{ config(
    materialized='table',
    engine=insight_engine('MergeTree'),
    order_by=['insight_tenant_id', 'entity_id', 'metric_date'],
    schema=var('gold_database'),
    settings={'allow_nullable_key': 1},
    tags=['gold'],
    query_settings=metric_serving_query_settings()
) }}

-- Materialized because ClickHouse inlines a CTE at every read:
-- collab_metric_evidence reads these days four times, and each read would
-- union and dedup all four activity classes again.

WITH
chat_days AS (
    SELECT
        insight_tenant_id,
        {{ collab_chat_entity_id() }} AS entity_id,
        {{ collab_chat_row_account('account_source_type') }} AS row_account_source_type,
        {{ collab_chat_row_account('account_source_id') }} AS row_account_source_id,
        {{ collab_chat_row_account('account_id') }} AS row_account_id,
        date AS metric_date,
        replaceOne(data_source, 'insight_', '') AS tool_value
    FROM {{ ref('class_collab_chat_activity') }} FINAL
    WHERE {{ collab_chat_rows_kept() }}
      AND total_chat_messages > 0
),

email_days AS (
    SELECT
        insight_tenant_id,
        {{ normalized_email('person_key') }} AS entity_id,
        date AS metric_date,
        replaceOne(data_source, 'insight_', '') AS tool_value
    FROM {{ ref('class_collab_email_activity') }} FINAL
    WHERE person_key LIKE '%@%'
      AND date IS NOT NULL
      AND sent_count > 0
),

document_days AS (
    SELECT
        insight_tenant_id,
        {{ normalized_email('person_key') }} AS entity_id,
        date AS metric_date,
        replaceOne(data_source, 'insight_', '') AS tool_value
    FROM {{ ref('class_collab_document_activity') }} FINAL
    WHERE person_key LIKE '%@%'
      AND date IS NOT NULL
      AND (
          viewed_or_edited_count > 0
          OR shared_internally_count > 0
          OR shared_externally_count > 0
      )
),

meeting_rows AS (
    SELECT
        insight_tenant_id,
        {{ collab_meeting_entity_id() }} AS entity_id,
        date AS metric_date,
        replaceOne(data_source, 'insight_', '') AS tool_value,
        meetings_attended + ifNull(calls_count, 0) AS meetings_and_calls_attended
    FROM {{ ref('class_collab_meeting_activity') }} FINAL
    WHERE {{ collab_meeting_rows_kept() }}
),

meeting_reporters AS (
    SELECT DISTINCT
        insight_tenant_id,
        entity_id
    FROM meeting_rows
),

active_days AS (
    SELECT DISTINCT
        insight_tenant_id,
        entity_id,
        row_account_source_type,
        row_account_source_id,
        row_account_id,
        metric_date,
        tool_value
    FROM (
        SELECT insight_tenant_id, entity_id, row_account_source_type, row_account_source_id, row_account_id, metric_date, tool_value
        FROM chat_days
        UNION ALL
        SELECT insight_tenant_id, entity_id, '' AS row_account_source_type, '' AS row_account_source_id, '' AS row_account_id, metric_date, tool_value
        FROM email_days
        UNION ALL
        SELECT insight_tenant_id, entity_id, '' AS row_account_source_type, '' AS row_account_source_id, '' AS row_account_id, metric_date, tool_value
        FROM document_days
        UNION ALL
        SELECT insight_tenant_id, entity_id, '' AS row_account_source_type, '' AS row_account_source_id, '' AS row_account_id, metric_date, tool_value
        FROM meeting_rows
        WHERE meetings_and_calls_attended > 0
    )
)

SELECT
    insight_tenant_id,
    entity_id,
    row_account_source_type,
    row_account_source_id,
    row_account_id,
    metric_date,
    tool_value,
    -- INVARIANT: 1 when any meeting source reported the key, on any day and
    -- with any count. Without a meeting source the meeting time of the key is
    -- unknown, so its days are neither meeting-free nor focus days.
    toUInt8((insight_tenant_id, entity_id) IN (
        SELECT
            insight_tenant_id,
            entity_id
        FROM meeting_reporters
    )) AS meeting_reported
FROM active_days
