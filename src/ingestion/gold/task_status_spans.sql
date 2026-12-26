{{ config(
    materialized='table',
    engine=insight_engine('MergeTree'),
    order_by=['insight_tenant_id', 'insight_source_id', 'issue_id', 'interval_start'],
    schema=var('gold_database'),
    alias='task_status_spans',
    tags=['gold'],
    query_settings=instance_query_settings({
        'max_memory_usage': 3221225472,
        'max_threads': 4,
        'max_bytes_before_external_group_by': 805306368,
        'max_bytes_before_external_sort': 805306368,
        'join_algorithm': 'grace_hash,hash'
    })
) }}

-- Per-issue status spans: each status event paired with the next. The last
-- span ends per CURRENT state — where it starts for currently-done issues,
-- live to build time otherwise. INVARIANT: never at `final_close_at`: that is
-- the entry into done, which precedes a later done-to-done move (the filter
-- below would drop that span) and a reopened issue's current span.
--
-- Materialized once per build (ClickHouse re-inlines every WITH reference);
-- the class read keeps FINAL (RMT parts are not duplicate-immune).

WITH
-- Matched by ROLE, not by vendor field id: `field_id` is vendor-specific, so a
-- literal here would only ever be one source's name for the status field.
status_events AS (
    SELECT
        fh.insight_tenant_id                                              AS insight_tenant_id,
        fh.insight_source_id                                      AS insight_source_id,
        fh.issue_id                                               AS issue_id,
        arrayMap(x -> (x.1.1, x.2),
                 arraySort(x -> x.1.2, groupArray(((fh.event_at, fh.event_order),
                                                   if(fh.data_source = 'youtrack' AND length(fh.value_ids) > 1, '', fh.value_ids[1]))))) AS evs
    FROM {{ ref('class_task_field_history') }} AS fh FINAL
    INNER JOIN {{ ref('task_field_roles_current') }} AS r
        ON r.insight_tenant_id = fh.insight_tenant_id
        AND r.insight_source_id = fh.insight_source_id
        AND r.data_source = fh.data_source
        AND r.field_id = fh.field_id
    WHERE r.role = 'status' AND fh.delta_action = 'set'
    GROUP BY fh.insight_tenant_id, fh.insight_source_id, fh.issue_id
)
SELECT
    iv.insight_tenant_id                                                             AS insight_tenant_id,
    iv.insight_source_id                                                     AS insight_source_id,
    iv.issue_id                                                              AS issue_id,
    iv.interval_start                                                        AS interval_start,
    iv.interval_end                                                          AS interval_end,
    st.status_category                                                       AS status_category,
    iv.duration_seconds                                                      AS duration_seconds
FROM (
    -- INVARIANT: the arrayJoin stays alone in its own SELECT list. Reading its
    -- elements beside it re-evaluates it per reference and squares the rows.
    SELECT
        insight_tenant_id,
        insight_source_id                                                    AS insight_source_id,
        issue_id                                                             AS issue_id,
        span.1                                                               AS interval_start,
        span.2                                                               AS interval_end,
        span.3                                                               AS status_id,
        toFloat64(greatest(toInt64(0), dateDiff('second', span.1, span.2)))  AS duration_seconds,
        issue_created_at                                                     AS issue_created_at
    FROM (
        SELECT
            e.insight_tenant_id                                                      AS insight_tenant_id,
            e.insight_source_id                                              AS insight_source_id,
            e.issue_id                                                       AS issue_id,
            s.created_at                                                     AS issue_created_at,
            arrayJoin(arrayMap(
                i -> (
                    (e.evs[i]).1,
                    if(i = length(e.evs),
                       if(s.status_category = 'done', (e.evs[i]).1, {{ reference_now() }}),
                       (e.evs[i + 1]).1),
                    (e.evs[i]).2
                ),
                range(1, length(e.evs) + 1)
            ))                                                               AS span
        FROM status_events AS e
        INNER JOIN {{ ref('task_issue_state') }} AS s
            ON s.insight_tenant_id = e.insight_tenant_id
            AND s.insight_source_id = e.insight_source_id
            AND s.issue_id = e.issue_id
    ) AS spans
) AS iv
LEFT JOIN {{ ref('class_task_statuses') }} AS st FINAL
    ON st.insight_tenant_id = iv.insight_tenant_id
    AND st.insight_source_id = iv.insight_source_id
    AND st.status_id = iv.status_id
WHERE iv.interval_start >= ifNull(iv.issue_created_at, toDateTime('1970-01-02'))
  AND iv.interval_end >= iv.interval_start
  AND iv.interval_end <= {{ reference_now() }} + INTERVAL 1 DAY
