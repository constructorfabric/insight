-- Fundamental gap: Enterprise reports `code_lines_added` (AI-accepted lines)
-- but does not expose `total_lines_added` (every keystroke including manual
-- edits). This is the same limitation every assistant-mode AI coder has —
-- Cursor exposes both because it sees keystrokes; Claude Code only sees its
-- own suggestions. Downstream metrics that need a denominator (e.g.,
-- `ai_loc_share_pct = accepted/total`) emit NULL for Enterprise rows; that
-- metric is Cursor-only by design.
--
-- One row per (user_id, date). claude_enterprise_users is a daily
-- snapshot, so we treat it as already aggregated at the (email, day)
-- grain. No SUM/argMax wrapping needed.
--
-- The commit/PR conditions of the filter catch days where Anthropic registers
-- a git event without a session counter.

{{ config(
    materialized='incremental',
    incremental_strategy='append',
    unique_key='unique_key',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    on_schema_change='append_new_columns',
    settings={'allow_nullable_key': 1},
    schema='staging',
    tags=['claude-enterprise', 'silver:class_ai_dev_usage']
) }}

SELECT
    {{ bronze_tenant() }}                                              AS insight_tenant_id,
    insight_source_id,
    CAST(concat(insight_tenant_id, '-', coalesce(insight_source_id, ''), '-', coalesce(user_id, ''), '-', coalesce(date, '')) AS String)
                                                                       AS unique_key,
    lower(trim(user_email))                                            AS email,
    CAST(NULL AS Nullable(String))                                     AS api_key_id,
    toDate(parseDateTimeBestEffortOrNull(date))                        AS day,
    'claude_code'                                                      AS tool,
    toUInt32(coalesce(code_session_count, 0))                          AS session_count,
    -- Same counter: a Claude Code session is the unit of conversation and the
    -- analytics API publishes no separate conversation count.
    toUInt32OrNull(toString(code_session_count))                       AS conversation_count,
    toUInt32(coalesce(code_lines_added, 0))                            AS lines_added,
    toNullable(toUInt32(coalesce(code_lines_removed, 0)))              AS lines_removed,
    -- Enterprise reports AI-accepted lines only — no view of total user keystrokes.
    -- ai_loc_share_pct downstream filters to tool='cursor' precisely because of this gap.
    CAST(NULL AS Nullable(UInt32))                                     AS total_lines_added,
    CAST(NULL AS Nullable(UInt32))                                     AS total_lines_removed,
    toNullable(toUInt32(coalesce(code_tool_accepted_count, 0)
           + coalesce(code_tool_rejected_count, 0)))                   AS tool_use_offered,
    toNullable(toUInt32(coalesce(code_tool_accepted_count, 0)))        AS tool_use_accepted,
    -- agent_sessions := no direct Enterprise equivalent. Enterprise's cowork_dispatch_turn_count
    -- represents agentic turns in Cowork (different product surface), not Code agent runs.
    CAST(NULL AS Nullable(UInt32))                                     AS agent_sessions,
    -- chat_requests: Enterprise has no Code-specific chat counter. Its chat_message_count
    -- covers Claude.ai chat turns (a different product surface than Code chat in IDEs/CLI),
    -- so attributing it here would mix surfaces.
    CAST(NULL AS Nullable(UInt32))                                     AS chat_requests,
    -- Cost is not surfaced per-user in Enterprise; tied to org subscription, not consumption.
    CAST(NULL AS Nullable(UInt32))                                     AS cost_cents,
    toNullable(toUInt32(coalesce(code_commit_count, 0)))               AS commits_count,
    toNullable(toUInt32(coalesce(code_pull_request_count, 0)))         AS pull_requests_count,
    -- prs_with_cc_count / prs_total_count: Claude Team-only (Anthropic GitHub-app attribution).
    -- Enterprise exposes code_pull_request_count (above, → pull_requests_count) but not the
    -- GitHub-app split between "PRs with CC active" and "total PRs in window".
    CAST(NULL AS Nullable(UInt32))                                     AS prs_with_cc_count,
    CAST(NULL AS Nullable(UInt32))                                     AS prs_total_count,
    -- Full tool-action breakdown (edit/write/multi_edit/notebook_edit accepted+rejected).
    claude_code_metrics_json                                           AS tool_action_breakdown_json,
    'claude_enterprise'                                                AS source,
    'insight_claude_enterprise'                                        AS data_source,
    parseDateTime64BestEffortOrNull(coalesce(collected_at, ''), 3)     AS collected_at,
    toUnixTimestamp64Milli(_airbyte_extracted_at)                      AS _version,
    -- The Enterprise analytics endpoint carries no seat lifecycle state.
    CAST(NULL AS Nullable(String))                                     AS seat_status
FROM (
    -- Re-emitted days under the 3-day
    -- incremental lookback accumulate multiple Bronze rows per (user_id, date)
    -- with different _airbyte_extracted_at. Keep only the latest.
    SELECT *
    FROM {{ source('bronze_claude_enterprise', 'claude_enterprise_users') }}
    ORDER BY _airbyte_extracted_at DESC
    LIMIT 1 BY insight_tenant_id, insight_source_id, user_id, date
)
WHERE user_email IS NOT NULL
  AND trim(user_email) != ''
  AND date IS NOT NULL
  AND (coalesce(code_session_count, 0) > 0
       OR coalesce(code_lines_added, 0) > 0
       OR coalesce(code_tool_accepted_count, 0) > 0
       OR coalesce(code_commit_count, 0) > 0
       OR coalesce(code_pull_request_count, 0) > 0)
{% if is_incremental() %}
  -- INVARIANT: the read-time arm admits an older day a backfill re-reads;
  -- the day window keeps re-deriving recent days whose joined streams arrive late.
  AND (
      toDate(parseDateTimeBestEffortOrNull(date)) > {{ instance_incremental_watermark('day', ['insight_tenant_id', 'insight_source_id'], ['insight_tenant_id', 'insight_source_id'], '3 DAY') }}
      OR toUnixTimestamp64Milli(_airbyte_extracted_at) > {{ instance_incremental_watermark('_version', ['insight_tenant_id', 'insight_source_id'], ['insight_tenant_id', 'insight_source_id']) }}
  )
{% endif %}
