{{ config(
    materialized='incremental',
    incremental_strategy='append',
    unique_key='unique_key',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    on_schema_change='append_new_columns',
    settings={'allow_nullable_key': 1},
    schema='staging',
    tags=['claude-enterprise', 'silver:class_ai_assistant_usage']
) }}

WITH base AS (
    SELECT
        {{ bronze_tenant() }}                       AS insight_tenant_id,
        insight_source_id,
        toDate(date)                                AS day,
        lower(trim(user_email))                     AS email,
        chat_conversation_count,
        chat_message_count,
        chat_files_uploaded_count,
        chat_artifacts_created_count,
        chat_projects_created_count,
        chat_projects_used_count,
        chat_skills_used_count,
        chat_connectors_used_count,
        chat_thinking_message_count,
        web_search_count,
        chat_metrics_json,
        excel_session_count,
        excel_message_count,
        powerpoint_session_count,
        powerpoint_message_count,
        office_metrics_json,
        cowork_session_count,
        cowork_message_count,
        cowork_action_count,
        cowork_dispatch_turn_count,
        cowork_skills_used_count,
        cowork_metrics_json,
        CAST(parseDateTime64BestEffortOrNull(coalesce(collected_at, ''), 3) AS Nullable(DateTime64(3))) AS collected_at,
        toUnixTimestamp64Milli(_airbyte_extracted_at) AS _version
    FROM (
        SELECT *
        FROM {{ source('bronze_claude_enterprise', 'claude_enterprise_users') }}
        ORDER BY _airbyte_extracted_at DESC
        LIMIT 1 BY insight_tenant_id, insight_source_id, user_id, date
    )
    WHERE user_email IS NOT NULL
      AND trim(user_email) != ''
    {% if is_incremental() %}
      -- INVARIANT: the read-time arm admits an older day a backfill re-reads;
      -- the day window keeps re-deriving recent days whose joined streams arrive late.
      AND (
          toDate(date) > {{ instance_incremental_watermark('day', ['insight_tenant_id', 'insight_source_id'], ['insight_tenant_id', 'insight_source_id'], '3 DAY') }}
          OR toUnixTimestamp64Milli(_airbyte_extracted_at) > {{ instance_incremental_watermark('_version', ['insight_tenant_id', 'insight_source_id'], ['insight_tenant_id', 'insight_source_id']) }}
      )
    {% endif %}
),

chat AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        CAST(concat(insight_tenant_id, '-', coalesce(insight_source_id, ''), '-', coalesce(email, ''), '-', toString(day), '-chat') AS String)
                                                                        AS unique_key,
        email,
        day,
        'claude'                                                        AS tool,
        'chat'                                                          AS surface,
        -- chat is not session-bounded in the API → session_count NULL
        CAST(NULL AS Nullable(UInt32))                                  AS session_count,
        toUInt32OrNull(toString(chat_conversation_count))               AS conversation_count,
        toUInt32OrNull(toString(chat_message_count))                    AS message_count,
        -- chat has no per-action counter (skills/connectors/thinking are tracked separately)
        CAST(NULL AS Nullable(UInt32))                                  AS action_count,
        toUInt32OrNull(toString(chat_files_uploaded_count))             AS files_uploaded_count,
        toUInt32OrNull(toString(chat_artifacts_created_count))          AS artifacts_created_count,
        toUInt32OrNull(toString(chat_projects_created_count))           AS projects_created_count,
        toUInt32OrNull(toString(chat_projects_used_count))              AS projects_used_count,
        toUInt32OrNull(toString(chat_skills_used_count))                AS skills_used_count,
        toUInt32OrNull(toString(chat_connectors_used_count))            AS connectors_used_count,
        toUInt32OrNull(toString(chat_thinking_message_count))           AS thinking_message_count,
        CAST(NULL AS Nullable(UInt32))                                  AS dispatch_turn_count,
        -- web_search emitted on its own surface='cross' row, not here
        CAST(NULL AS Nullable(UInt32))                                  AS search_count,
        CAST(NULL AS Nullable(UInt32))                                  AS cost_cents,
        chat_metrics_json                                               AS surface_metrics_json,
        'claude_enterprise'                                             AS source,
        'insight_claude_enterprise'                                     AS data_source,
        collected_at,
        _version
    FROM base
    -- Emit a chat row whenever ANY chat-surface counter is non-zero. Anthropic
    -- can report file uploads / skills / thinking turns on days with no logged
    -- conversation or message; a narrower filter would silently drop those rows.
    WHERE coalesce(chat_conversation_count, 0) > 0
       OR coalesce(chat_message_count, 0) > 0
       OR coalesce(chat_files_uploaded_count, 0) > 0
       OR coalesce(chat_artifacts_created_count, 0) > 0
       OR coalesce(chat_projects_created_count, 0) > 0
       OR coalesce(chat_projects_used_count, 0) > 0
       OR coalesce(chat_skills_used_count, 0) > 0
       OR coalesce(chat_connectors_used_count, 0) > 0
       OR coalesce(chat_thinking_message_count, 0) > 0
),

excel AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        CAST(concat(insight_tenant_id, '-', coalesce(insight_source_id, ''), '-', coalesce(email, ''), '-', toString(day), '-excel') AS String)
                                                                        AS unique_key,
        email,
        day,
        'claude'                                                        AS tool,
        'excel'                                                         AS surface,
        toUInt32OrNull(toString(excel_session_count))                   AS session_count,
        CAST(NULL AS Nullable(UInt32))                                  AS conversation_count,
        toUInt32OrNull(toString(excel_message_count))                   AS message_count,
        CAST(NULL AS Nullable(UInt32))                                  AS action_count,
        CAST(NULL AS Nullable(UInt32))                                  AS files_uploaded_count,
        CAST(NULL AS Nullable(UInt32))                                  AS artifacts_created_count,
        CAST(NULL AS Nullable(UInt32))                                  AS projects_created_count,
        CAST(NULL AS Nullable(UInt32))                                  AS projects_used_count,
        CAST(NULL AS Nullable(UInt32))                                  AS skills_used_count,
        CAST(NULL AS Nullable(UInt32))                                  AS connectors_used_count,
        CAST(NULL AS Nullable(UInt32))                                  AS thinking_message_count,
        CAST(NULL AS Nullable(UInt32))                                  AS dispatch_turn_count,
        CAST(NULL AS Nullable(UInt32))                                  AS search_count,
        CAST(NULL AS Nullable(UInt32))                                  AS cost_cents,
        office_metrics_json                                             AS surface_metrics_json,
        'claude_enterprise'                                             AS source,
        'insight_claude_enterprise'                                     AS data_source,
        collected_at,
        _version
    FROM base
    WHERE coalesce(excel_session_count, 0) > 0
       OR coalesce(excel_message_count, 0) > 0
),

powerpoint AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        CAST(concat(insight_tenant_id, '-', coalesce(insight_source_id, ''), '-', coalesce(email, ''), '-', toString(day), '-powerpoint') AS String)
                                                                        AS unique_key,
        email,
        day,
        'claude'                                                        AS tool,
        'powerpoint'                                                    AS surface,
        toUInt32OrNull(toString(powerpoint_session_count))              AS session_count,
        CAST(NULL AS Nullable(UInt32))                                  AS conversation_count,
        toUInt32OrNull(toString(powerpoint_message_count))              AS message_count,
        CAST(NULL AS Nullable(UInt32))                                  AS action_count,
        CAST(NULL AS Nullable(UInt32))                                  AS files_uploaded_count,
        CAST(NULL AS Nullable(UInt32))                                  AS artifacts_created_count,
        CAST(NULL AS Nullable(UInt32))                                  AS projects_created_count,
        CAST(NULL AS Nullable(UInt32))                                  AS projects_used_count,
        CAST(NULL AS Nullable(UInt32))                                  AS skills_used_count,
        CAST(NULL AS Nullable(UInt32))                                  AS connectors_used_count,
        CAST(NULL AS Nullable(UInt32))                                  AS thinking_message_count,
        CAST(NULL AS Nullable(UInt32))                                  AS dispatch_turn_count,
        CAST(NULL AS Nullable(UInt32))                                  AS search_count,
        CAST(NULL AS Nullable(UInt32))                                  AS cost_cents,
        office_metrics_json                                             AS surface_metrics_json,
        'claude_enterprise'                                             AS source,
        'insight_claude_enterprise'                                     AS data_source,
        collected_at,
        _version
    FROM base
    WHERE coalesce(powerpoint_session_count, 0) > 0
       OR coalesce(powerpoint_message_count, 0) > 0
),

cowork AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        CAST(concat(insight_tenant_id, '-', coalesce(insight_source_id, ''), '-', coalesce(email, ''), '-', toString(day), '-cowork') AS String)
                                                                        AS unique_key,
        email,
        day,
        'claude'                                                        AS tool,
        'cowork'                                                        AS surface,
        toUInt32OrNull(toString(cowork_session_count))                  AS session_count,
        CAST(NULL AS Nullable(UInt32))                                  AS conversation_count,
        toUInt32OrNull(toString(cowork_message_count))                  AS message_count,
        toUInt32OrNull(toString(cowork_action_count))                   AS action_count,
        CAST(NULL AS Nullable(UInt32))                                  AS files_uploaded_count,
        CAST(NULL AS Nullable(UInt32))                                  AS artifacts_created_count,
        CAST(NULL AS Nullable(UInt32))                                  AS projects_created_count,
        CAST(NULL AS Nullable(UInt32))                                  AS projects_used_count,
        toUInt32OrNull(toString(cowork_skills_used_count))              AS skills_used_count,
        CAST(NULL AS Nullable(UInt32))                                  AS connectors_used_count,
        CAST(NULL AS Nullable(UInt32))                                  AS thinking_message_count,
        toUInt32OrNull(toString(cowork_dispatch_turn_count))            AS dispatch_turn_count,
        CAST(NULL AS Nullable(UInt32))                                  AS search_count,
        CAST(NULL AS Nullable(UInt32))                                  AS cost_cents,
        cowork_metrics_json                                             AS surface_metrics_json,
        'claude_enterprise'                                             AS source,
        'insight_claude_enterprise'                                     AS data_source,
        collected_at,
        _version
    FROM base
    -- Same broad filter as chat: emit row whenever any cowork counter signals
    -- activity. Action-only / dispatch-only days are observed in real data.
    WHERE coalesce(cowork_session_count, 0) > 0
       OR coalesce(cowork_message_count, 0) > 0
       OR coalesce(cowork_action_count, 0) > 0
       OR coalesce(cowork_dispatch_turn_count, 0) > 0
       OR coalesce(cowork_skills_used_count, 0) > 0
),

-- web_search is cross-surface (not attributable to chat / excel /
-- powerpoint / cowork specifically). Emitted as its own row with search_count
-- populated and all other counters NULL — keeps the per-surface schema clean.
cross_surface AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        CAST(concat(insight_tenant_id, '-', coalesce(insight_source_id, ''), '-', coalesce(email, ''), '-', toString(day), '-cross') AS String)
                                                                        AS unique_key,
        email,
        day,
        'claude'                                                        AS tool,
        'cross'                                                         AS surface,
        CAST(NULL AS Nullable(UInt32))                                  AS session_count,
        CAST(NULL AS Nullable(UInt32))                                  AS conversation_count,
        CAST(NULL AS Nullable(UInt32))                                  AS message_count,
        CAST(NULL AS Nullable(UInt32))                                  AS action_count,
        CAST(NULL AS Nullable(UInt32))                                  AS files_uploaded_count,
        CAST(NULL AS Nullable(UInt32))                                  AS artifacts_created_count,
        CAST(NULL AS Nullable(UInt32))                                  AS projects_created_count,
        CAST(NULL AS Nullable(UInt32))                                  AS projects_used_count,
        CAST(NULL AS Nullable(UInt32))                                  AS skills_used_count,
        CAST(NULL AS Nullable(UInt32))                                  AS connectors_used_count,
        CAST(NULL AS Nullable(UInt32))                                  AS thinking_message_count,
        CAST(NULL AS Nullable(UInt32))                                  AS dispatch_turn_count,
        toUInt32OrNull(toString(web_search_count))                      AS search_count,
        CAST(NULL AS Nullable(UInt32))                                  AS cost_cents,
        CAST(NULL AS Nullable(String))                                  AS surface_metrics_json,
        'claude_enterprise'                                             AS source,
        'insight_claude_enterprise'                                     AS data_source,
        collected_at,
        _version
    FROM base
    WHERE coalesce(web_search_count, 0) > 0
)

SELECT * FROM chat
UNION ALL
SELECT * FROM excel
UNION ALL
SELECT * FROM powerpoint
UNION ALL
SELECT * FROM cowork
UNION ALL
SELECT * FROM cross_surface
