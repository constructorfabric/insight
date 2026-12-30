{{ metric_evidence_table() }}

-- Keyed by the source identity through `normalized_email()`, not by person:
-- the analytics runtime resolves through `identity.person_map` while it serves.
-- An unresolvable row stays and starts counting the moment it resolves.
SELECT
    src.insight_tenant_id,
    src.source_key,
    src.entity_type,
    {{ normalized_email('src.entity_id') }} AS entity_id,
    -- No account-keyed facts here; '' leaves the account join unmatched.
    '' AS account_source_type,
    '' AS account_source_id,
    '' AS account_id,
    src.metric_date,
    src.observed_at,
    src.measure_key,
    src.record_id,
    src.record_kind,
    src.granularity,
    src.record_label,
    src.contribution,
    src.subject_key,
    src.dimensions,
    src.details
FROM (


WITH
-- INVARIANT: each class relation has one reader. ClickHouse inlines a CTE at
-- each reference, so one measure branch per reference reads the table again.
ai_dev_usage_source AS (
    SELECT
        insight_tenant_id,
        {{ normalized_email('email') }} AS entity_id,
        day AS metric_date,
        [
            tuple('accepted_lines', toNullable(toFloat64(lines_added)), tool_dimensions),
            tuple('removed_lines', toNullable(toFloat64(lines_removed)), tool_dimensions),
            tuple('active_day', toNullable(toFloat64(1)), empty_dimensions),
            tuple('cost_usd', toNullable(toFloat64(cost_cents / 100)), tool_dimensions),
            tuple('accepted_edit_actions', toNullable(toFloat64(tool_use_accepted)), tool_dimensions),
            tuple('tool_use_offered', toNullable(toFloat64(tool_use_offered)), tool_dimensions),
            tuple('dev_conversations', toNullable(toFloat64(conversation_count)), tool_dimensions),
            tuple('prs_with_assistant', toNullable(toFloat64(prs_with_cc_count)), tool_dimensions),
            tuple('prs_total', toNullable(toFloat64(prs_total_count)), tool_dimensions)
        ] AS measures
    FROM (
        SELECT
            insight_tenant_id,
            email,
            day,
            CAST([] AS Array(Tuple(key String, value String, label Nullable(String)))) AS empty_dimensions,
            CAST(
                [
                    tuple('tool', tool, {{ ai_tool_label('tool') }}),
                    -- Seat state as of the last read, not as of metric_date: the
                    -- sources restate it for every day they re-read. 'unknown'
                    -- where the source has no seat lifecycle concept.
                    tuple('seat_status', coalesce(seat_status, 'unknown'), CAST(NULL AS Nullable(String)))
                ] AS Array(Tuple(key String, value String, label Nullable(String)))
            ) AS tool_dimensions,
            conversation_count,
            lines_added,
            lines_removed,
            tool_use_offered,
            tool_use_accepted,
            cost_cents,
            prs_with_cc_count,
            prs_total_count
        FROM {{ ref('class_ai_dev_usage') }}
        WHERE email IS NOT NULL
          AND email != ''
    )
),

ai_assistant_usage_source AS (
    SELECT
        insight_tenant_id,
        {{ normalized_email('email') }} AS entity_id,
        day AS metric_date,
        [
            tuple('active_day', toNullable(toFloat64(1)), empty_dimensions),
            tuple('cost_usd', toNullable(toFloat64(cost_cents / 100)), tool_dimensions),
            tuple('assistant_messages', toNullable(toFloat64(message_count)), tool_surface_dimensions),
            tuple('assistant_actions', toNullable(toFloat64(action_count)), tool_surface_dimensions),
            tuple('chat_assistant_conversations',
                  if(surface = 'chat', toNullable(toFloat64(conversation_count)), NULL),
                  tool_surface_dimensions)
        ] AS measures
    FROM (
        SELECT
            insight_tenant_id,
            email,
            day,
            surface,
            CAST([] AS Array(Tuple(key String, value String, label Nullable(String)))) AS empty_dimensions,
            CAST(
                [tuple('tool', tool, {{ ai_tool_label('tool') }})]
                AS Array(Tuple(key String, value String, label Nullable(String)))
            ) AS tool_dimensions,
            CAST(
                [
                    tuple('tool', tool, {{ ai_tool_label('tool') }}),
                    tuple('surface', surface, {{ ai_surface_label('surface') }})
                ] AS Array(Tuple(key String, value String, label Nullable(String)))
            ) AS tool_surface_dimensions,
            conversation_count,
            message_count,
            action_count,
            cost_cents
        FROM {{ ref('class_ai_assistant_usage') }}
        WHERE email IS NOT NULL
          AND email != ''
    )
),

measure_observations AS (
    SELECT
        insight_tenant_id,
        entity_id,
        metric_date,
        measure.1 AS measure_key,
        measure.2 AS measure_value,
        measure.3 AS dimensions
    FROM (
        SELECT insight_tenant_id, entity_id, metric_date, measures FROM ai_dev_usage_source
        UNION ALL
        SELECT insight_tenant_id, entity_id, metric_date, measures FROM ai_assistant_usage_source
    )
    ARRAY JOIN measures AS measure
),

-- A measure with no stated value in a group emits no row. `active_day` counts
-- the day once, whatever the number of rows and sources.
evidence_summaries AS (
    SELECT
        insight_tenant_id,
        entity_id,
        metric_date,
        measure_key,
        if(measure_key = 'active_day',
           toNullable(toFloat64(1)),
           toNullable(sumIf(measure_value, measure_value IS NOT NULL))) AS value,
        dimensions
    FROM measure_observations
    GROUP BY insight_tenant_id, entity_id, metric_date, measure_key, dimensions
    HAVING countIf(measure_value IS NOT NULL) > 0
)
SELECT
    assumeNotNull(insight_tenant_id) AS insight_tenant_id,
    'ai_usage' AS source_key,
    'person' AS entity_type,
    assumeNotNull(entity_id) AS entity_id,
    assumeNotNull(metric_date) AS metric_date,
    CAST(NULL AS Nullable(DateTime64(3))) AS observed_at,
    measure_key,
    concat(
        toString(metric_date),
        ':',
        measure_key,
        ':',
        hex(sipHash128(toString(arrayMap(d -> tuple(d.1, d.2), dimensions))))
    ) AS record_id,
    measure_key AS record_kind,
    if(measure_key = 'active_day', 'derived_population', 'source_summary') AS granularity,
    replaceAll(measure_key, '_', ' ') AS record_label,
    value AS contribution,
    CAST(NULL AS Nullable(String)) AS subject_key,
    dimensions,
    CAST(map() AS Map(String, String)) AS details
FROM evidence_summaries
WHERE entity_id IS NOT NULL
  AND metric_date IS NOT NULL
) AS src
