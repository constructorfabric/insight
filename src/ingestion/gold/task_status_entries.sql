{{ config(
    materialized='table',
    engine=insight_engine('MergeTree'),
    order_by=['insight_tenant_id', 'insight_source_id', 'issue_id', 'entered_at'],
    schema=var('gold_database'),
    alias='task_status_entries',
    tags=['gold'],
    query_settings=instance_query_settings({
        'max_memory_usage': 3221225472,
        'max_threads': 4,
        'max_bytes_before_external_group_by': 805306368,
        'max_bytes_before_external_sort': 805306368,
        'join_algorithm': 'grace_hash,hash'
    })
) }}

-- One row per entry of an issue into a status, with the assignee at that moment.
-- Fields match by ROLE (`task_field_roles_current`), never by vendor field id.

WITH
role_history AS (
    SELECT
        fh.insight_tenant_id                                                  AS insight_tenant_id,
        fh.insight_source_id                                                  AS insight_source_id,
        fh.issue_id                                                           AS issue_id,
        fh.event_order                                                        AS event_order,
        fh.event_at                                                           AS event_at,
        CAST(fh.event_kind AS String)                                         AS event_kind,
        ifNull(fh.author_id, '')                                              AS author_account_id,
        r.role                                                                AS role,
        -- INVARIANT: a YouTrack value set wider than one has no single value;
        -- `task_issue_state` and `task_status_spans` read it the same way.
        if(fh.data_source = 'youtrack' AND length(fh.value_ids) > 1, '', fh.value_ids[1]) AS value_id
    FROM {{ ref('class_task_field_history') }} AS fh FINAL
    INNER JOIN {{ ref('task_field_roles_current') }} AS r
        ON r.insight_tenant_id = fh.insight_tenant_id
        AND r.insight_source_id = fh.insight_source_id
        AND r.data_source = fh.data_source
        AND r.field_id = fh.field_id
    WHERE r.role IN ('status', 'assignee', 'resolution')
      AND fh.delta_action = 'set'
),

instants AS (
    SELECT
        *,
        -- INVARIANT: the initial markers of an issue are one instant, before
        -- every change. Within an instant the rank follows field ids or the
        -- source's list order, not time.
        if(event_kind = 'synthetic_initial', toInt64(-1), toUnixTimestamp64Milli(toDateTime64(event_at, 3))) AS instant,
        countIf(role = 'status') OVER (
            PARTITION BY insight_tenant_id, insight_source_id, issue_id
            ORDER BY instant
            RANGE BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW
        ) AS status_stay
    FROM role_history
),

fields_in_force AS (
    SELECT
        *,
        argMaxIf(value_id, (instant, event_order), role = 'assignee') OVER (
            PARTITION BY insight_tenant_id, insight_source_id, issue_id
            ORDER BY instant
            RANGE BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
        ) AS assignee_before,
        argMaxIf(value_id, (instant, event_order), role = 'assignee') OVER (
            PARTITION BY insight_tenant_id, insight_source_id, issue_id
            ORDER BY instant
            RANGE BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW
        ) AS assignee_after,
        argMaxIf(value_id, (instant, event_order), role = 'resolution') OVER (
            PARTITION BY insight_tenant_id, insight_source_id, issue_id
            ORDER BY status_stay
            RANGE BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW
        ) AS resolution_id
    FROM instants
),

timeline AS (
    SELECT
        * EXCEPT (instant, status_stay, assignee_before, assignee_after),
        assignee_after AS assignee_account_id,
        if(assignee_before = '' OR (assignee_after != '' AND assignee_after = author_account_id),
           assignee_after, assignee_before) AS worker_account_id
    FROM fields_in_force
),

status_events AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        issue_id,
        event_order,
        event_at,
        event_kind,
        author_account_id,
        value_id AS status_id,
        assignee_account_id,
        worker_account_id,
        resolution_id,
        lagInFrame(value_id, 1, '') OVER neighbours AS previous_status_id,
        lagInFrame(event_kind, 1, '') OVER neighbours AS previous_event_kind,
        leadInFrame(value_id, 1, '') OVER neighbours AS next_status_id,
        leadInFrame(event_kind, 1, '') OVER neighbours AS next_event_kind
    FROM timeline
    WHERE role = 'status'
    WINDOW neighbours AS (
        PARTITION BY insight_tenant_id, insight_source_id, issue_id
        ORDER BY event_order
        ROWS BETWEEN 1 PRECEDING AND 1 FOLLOWING
    )
),

status_entries AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        issue_id,
        event_order,
        event_at,
        event_kind,
        author_account_id,
        status_id,
        assignee_account_id,
        worker_account_id,
        resolution_id
    FROM status_events
    -- INVARIANT: a done status that no event recorded comes twice: at creation,
    -- and as a `snapshot_diff` at the date the source gives, which is the entry.
    WHERE status_id != ''
      AND if(status_id = previous_status_id,
             event_kind = 'snapshot_diff' AND previous_event_kind = 'synthetic_initial',
             NOT (event_kind = 'synthetic_initial' AND next_event_kind = 'snapshot_diff'
                  AND next_status_id = status_id))
),

status_kind_map AS (
    {{ field_value_map_decisions('status_kind') }}
),

status_kind_default AS (
    {{ field_value_default_decisions('status_kind') }}
),

resolution_map AS (
    {{ field_value_map_decisions('resolution') }}
),

resolution_default AS (
    {{ field_value_default_decisions('resolution') }}
),

-- INVARIANT: no email filter, and the entry joins this LEFT. An account with
-- no email keeps its entry; identity resolves it through the account columns.
task_users AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        user_id,
        if(email LIKE '%@%', {{ normalized_email('email') }}, '') AS email
    FROM {{ ref('class_task_users') }} FINAL
)

SELECT
    e.insight_tenant_id                                                      AS insight_tenant_id,
    coalesce(u.email, '')                                                    AS entity_id,
    {{ task_account_source_type('s.data_source') }}                          AS account_source_type,
    e.insight_source_id                                                      AS account_source_id,
    e.assignee_account_id                                                    AS account_id,
    coalesce(w.email, '')                                                    AS worker_entity_id,
    e.worker_account_id                                                      AS worker_account_id,
    e.insight_source_id                                                      AS insight_source_id,
    s.data_source                                                            AS data_source,
    e.issue_id                                                               AS issue_id,
    s.id_readable                                                            AS id_readable,
    -- The key prefix the tracker shows: 'PROJ' of 'PROJ-7', 'owner/repo' of
    -- 'owner/repo#12'. A moved issue carries the key of its current project.
    if(position(s.id_readable, '#') > 0,
       splitByChar('#', s.id_readable)[1],
       extract(s.id_readable, '^(.+)-[0-9]+$'))                              AS project_key,
    s.title                                                                  AS title,
    s.issue_type_name                                                        AS issue_type_name,
    s.issue_kind                                                             AS issue_kind,
    e.status_id                                                              AS status_id,
    st.status_name                                                           AS status_name,
    st.status_category                                                       AS status_category,
    coalesce(
        nullIf(toString(km.target_value), ''),
        nullIf(toString(kd.default_value), ''),
        'unknown')                                                           AS status_kind,
    if(e.resolution_id = '', 'unknown', coalesce(
        nullIf(toString(rm.target_value), ''),
        nullIf(toString(rd.default_value), ''),
        'unknown'))                                                          AS resolution_kind,
    e.event_at                                                               AS entered_at,
    e.event_kind                                                             AS event_kind,
    e.author_account_id                                                      AS author_account_id,
    e.event_order                                                            AS event_order
FROM status_entries AS e
INNER JOIN {{ ref('task_issue_state') }} AS s
    ON s.insight_tenant_id = e.insight_tenant_id
    AND s.insight_source_id = e.insight_source_id
    AND s.issue_id = e.issue_id
LEFT JOIN task_users AS u
    ON u.insight_tenant_id = e.insight_tenant_id
    AND u.insight_source_id = e.insight_source_id
    AND u.user_id = e.assignee_account_id
LEFT JOIN task_users AS w
    ON w.insight_tenant_id = e.insight_tenant_id
    AND w.insight_source_id = e.insight_source_id
    AND w.user_id = e.worker_account_id
LEFT JOIN {{ ref('class_task_statuses') }} AS st FINAL
    ON st.insight_tenant_id = e.insight_tenant_id
    AND st.insight_source_id = e.insight_source_id
    AND st.status_id = e.status_id
LEFT JOIN status_kind_map AS km
    ON km.insight_tenant_id = e.insight_tenant_id
    AND km.insight_source_id = e.insight_source_id
    AND km.source_key = e.status_id
LEFT JOIN status_kind_default AS kd
    ON kd.insight_tenant_id = e.insight_tenant_id
    AND kd.insight_source_id = e.insight_source_id
LEFT JOIN resolution_map AS rm
    ON rm.insight_tenant_id = e.insight_tenant_id
    AND rm.insight_source_id = e.insight_source_id
    AND rm.source_key = e.resolution_id
LEFT JOIN resolution_default AS rd
    ON rd.insight_tenant_id = e.insight_tenant_id
    AND rd.insight_source_id = e.insight_source_id
