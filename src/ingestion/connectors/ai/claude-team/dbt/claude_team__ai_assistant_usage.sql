{{ config(
    materialized='incremental',
    incremental_strategy='append',
    unique_key='unique_key',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    on_schema_change='append_new_columns',
    settings={'allow_nullable_key': 1},
    schema='staging',
    tags=['claude-team', 'silver:class_ai_assistant_usage']
) }}

{%- set member_fields = [
    'account_uuid', 'name', 'email', 'role', 'seat_tier',
    'chat_count', 'message_count', 'projects_created_count', 'projects_used_count',
    'pull_request_count', 'code_session_count', 'file_edit_count',
    'cowork_session_count', 'cowork_message_count',
    'artifacts_created_count', 'code_artifacts_created_count', 'cowork_artifacts_created_count',
    'days_active', 'estimated_spend_us_dollars', 'last_active', 'marble_heron_message_count'
] %}

-- INVARIANT: bronze keeps every read and staging keeps the newest version per
-- member, day and surface, so each member is served from the newest admitted read
-- that holds them and a rejected read changes nothing, in a full rebuild too.
WITH admitted_reads AS (

    SELECT
        insight_tenant_id,
        insight_source_id,
        day,
        read_id
    FROM ({{ claude_team_member_activity_reads() }})
    WHERE verdict = 'admitted'

),

member_days AS (

    SELECT
        {{ bronze_tenant() }}                           AS insight_tenant_id,
        insight_source_id,
        lower(trim(email))                              AS email,
        toDate(metric_date)                             AS day,
        toUInt32OrNull(toString(chat_count))            AS chat_conversations,
        toUInt32OrNull(toString(message_count))         AS chat_messages,
        toUInt32OrNull(toString(cowork_session_count))  AS cowork_sessions,
        toUInt32OrNull(toString(cowork_message_count))  AS cowork_messages,
        CAST(toJSONString(map(
            {%- for field in member_fields %}
            '{{ field }}', ifNull(toString({{ field }}), ''){{ ',' if not loop.last }}
            {%- endfor %}
        )) AS Nullable(String))                         AS member_json,
        data_source,
        CAST(_airbyte_extracted_at AS Nullable(DateTime64(3))) AS collected_at,
        toUnixTimestamp64Milli(_airbyte_extracted_at)          AS _version
    FROM {{ source('bronze_claude_team', 'claude_team_member_activity') }}
    WHERE email IS NOT NULL
      AND trim(email) != ''
      AND metric_date IS NOT NULL
      AND (insight_tenant_id,
           coalesce(insight_source_id, ''),
           toDate(metric_date),
           JSONExtractInt(_airbyte_meta, 'sync_id')) IN (
              SELECT insight_tenant_id, insight_source_id, day, read_id FROM admitted_reads
          )
    {% if is_incremental() %}
      -- INVARIANT: the boundary is the extraction time, not `day`, so days a
      -- backfill or a failed transform left behind are still admitted (#4297).
      AND _airbyte_extracted_at > {{ instance_incremental_watermark('collected_at', ['insight_tenant_id', 'insight_source_id'], ['insight_tenant_id', 'insight_source_id'], '3 DAY') }}
    {% endif %}

),

chat AS (

    SELECT
        insight_tenant_id,
        insight_source_id,
        CAST(concat(insight_tenant_id, '-', coalesce(insight_source_id, ''), '-', email, '-', toString(day), '-chat') AS String)
                                                        AS unique_key,
        email,
        day,
        'claude'                                        AS tool,
        'chat'                                          AS surface,
        CAST(NULL AS Nullable(UInt32))                  AS session_count,
        chat_conversations                              AS conversation_count,
        chat_messages                                   AS message_count,
        CAST(NULL AS Nullable(UInt32))                  AS action_count,
        CAST(NULL AS Nullable(UInt32))                  AS files_uploaded_count,
        CAST(NULL AS Nullable(UInt32))                  AS artifacts_created_count,
        CAST(NULL AS Nullable(UInt32))                  AS projects_created_count,
        CAST(NULL AS Nullable(UInt32))                  AS projects_used_count,
        CAST(NULL AS Nullable(UInt32))                  AS skills_used_count,
        CAST(NULL AS Nullable(UInt32))                  AS connectors_used_count,
        CAST(NULL AS Nullable(UInt32))                  AS thinking_message_count,
        CAST(NULL AS Nullable(UInt32))                  AS dispatch_turn_count,
        CAST(NULL AS Nullable(UInt32))                  AS search_count,
        CAST(NULL AS Nullable(UInt32))                  AS cost_cents,
        member_json                                     AS surface_metrics_json,
        'claude_team'                                   AS source,
        data_source,
        collected_at,
        _version
    FROM member_days
    -- INVARIANT: only counters this surface emits admit its row, or the row
    -- carries no activity assert_ai_assistant_usage_rows_active can see.
    WHERE coalesce(chat_conversations, 0) > 0
       OR coalesce(chat_messages, 0) > 0

),

cowork AS (

    SELECT
        insight_tenant_id,
        insight_source_id,
        CAST(concat(insight_tenant_id, '-', coalesce(insight_source_id, ''), '-', email, '-', toString(day), '-cowork') AS String)
                                                        AS unique_key,
        email,
        day,
        'claude'                                        AS tool,
        'cowork'                                        AS surface,
        cowork_sessions                                 AS session_count,
        CAST(NULL AS Nullable(UInt32))                  AS conversation_count,
        cowork_messages                                 AS message_count,
        CAST(NULL AS Nullable(UInt32))                  AS action_count,
        CAST(NULL AS Nullable(UInt32))                  AS files_uploaded_count,
        CAST(NULL AS Nullable(UInt32))                  AS artifacts_created_count,
        CAST(NULL AS Nullable(UInt32))                  AS projects_created_count,
        CAST(NULL AS Nullable(UInt32))                  AS projects_used_count,
        CAST(NULL AS Nullable(UInt32))                  AS skills_used_count,
        CAST(NULL AS Nullable(UInt32))                  AS connectors_used_count,
        CAST(NULL AS Nullable(UInt32))                  AS thinking_message_count,
        CAST(NULL AS Nullable(UInt32))                  AS dispatch_turn_count,
        CAST(NULL AS Nullable(UInt32))                  AS search_count,
        CAST(NULL AS Nullable(UInt32))                  AS cost_cents,
        member_json                                     AS surface_metrics_json,
        'claude_team'                                   AS source,
        data_source,
        collected_at,
        _version
    FROM member_days
    WHERE coalesce(cowork_sessions, 0) > 0
       OR coalesce(cowork_messages, 0) > 0

)

SELECT * FROM chat
UNION ALL
SELECT * FROM cowork
