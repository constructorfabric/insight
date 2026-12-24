{{ config(
    materialized='table',
    engine=insight_engine('MergeTree'),
    order_by=['insight_tenant_id', 'insight_source_id', 'issue_id', 'outcome_at'],
    schema=var('gold_database'),
    alias='task_issue_outcomes',
    tags=['gold'],
    query_settings=instance_query_settings({
        'max_memory_usage': 3221225472,
        'max_threads': 4,
        'max_bytes_before_external_group_by': 805306368,
        'max_bytes_before_external_sort': 805306368,
        'join_algorithm': 'grace_hash,hash'
    })
) }}

{% set issue_key = 'insight_tenant_id, insight_source_id, issue_id' %}

WITH
moves AS (
    SELECT
        insight_tenant_id,
        entity_id,
        account_source_type,
        account_source_id,
        account_id,
        insight_source_id,
        data_source,
        issue_id,
        id_readable,
        project_key,
        title,
        status_id,
        event_order,
        entered_at,
        multiIf(
            status_kind = 'cancelled', 'cancelled',
            status_kind = 'verification', 'verification',
            ifNull(toString(status_category), '') = 'done', 'closed',
            'work') AS phase,
        leadInFrame(toNullable(entered_at)) OVER issue_history AS left_at,
        leadInFrame(author_account_id) OVER issue_history AS left_by
    FROM {{ ref('task_status_entries') }}
    WINDOW issue_history AS (
        PARTITION BY {{ issue_key }} ORDER BY event_order
        ROWS BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING
    )
),

bulk_moves AS (
    SELECT
        *,
        uniqExact(issue_id) OVER (
            PARTITION BY insight_tenant_id, insight_source_id, project_key, status_id, left_by
            ORDER BY toUnixTimestamp(ifNull(left_at, toDateTime64(0, 3)))
            RANGE BETWEEN 60 PRECEDING AND 60 FOLLOWING
        ) >= 5 AS left_in_bulk
    FROM moves
),

excluded_accounts AS (
    SELECT insight_tenant_id, source_type, insight_source_id, account_id
    FROM {{ ref('account_assignment') }}
    WHERE person_id = {{ excluded_person_id() }}
),

steps AS (
    SELECT
        m.insight_tenant_id AS insight_tenant_id,
        m.entity_id AS entity_id,
        m.account_source_type AS account_source_type,
        m.account_source_id AS account_source_id,
        m.account_id AS account_id,
        m.insight_source_id AS insight_source_id,
        m.data_source AS data_source,
        m.issue_id AS issue_id,
        m.id_readable AS id_readable,
        m.title AS title,
        m.event_order AS event_order,
        m.entered_at AS entered_at,
        m.phase AS phase,
        m.left_at AS left_at,
        coalesce(x.account_id, '') = '' AND NOT m.left_in_bulk AS left_by_choice
    FROM bulk_moves AS m
    LEFT JOIN excluded_accounts AS x
        ON x.insight_tenant_id = m.insight_tenant_id
        AND x.source_type = m.account_source_type
        AND x.insight_source_id = toUUID(UUIDNumToString(sipHash128(m.insight_source_id)))
        AND x.account_id = lower(trimBoth(m.left_by))
    WHERE m.left_at IS NULL
       OR m.left_at >= m.entered_at + INTERVAL 5 MINUTE
),

judged_steps AS (
    SELECT
        * EXCEPT (phase, next_phase, next_phase_at),
        if(phase = 'closed' AND next_phase = 'verification' AND next_phase_at <= entered_at + INTERVAL 14 DAY,
           'verification', phase) AS phase
    FROM (
        SELECT
            *,
            any(if(phase != 'closed', toNullable(phase), NULL)) OVER later_steps AS next_phase,
            any(if(phase != 'closed', toNullable(entered_at), NULL)) OVER later_steps AS next_phase_at
        FROM steps
        WINDOW later_steps AS (
            PARTITION BY {{ issue_key }} ORDER BY event_order
            ROWS BETWEEN 1 FOLLOWING AND UNBOUNDED FOLLOWING
        )
    )
),

numbered_steps AS (
    SELECT
        *,
        sum(starts_visit) OVER (PARTITION BY {{ issue_key }} ORDER BY event_order) AS visit
    FROM (
        SELECT
            *,
            phase != lagInFrame(phase, 1, '') OVER (
                PARTITION BY {{ issue_key }} ORDER BY event_order
                ROWS BETWEEN 1 PRECEDING AND CURRENT ROW
            ) AS starts_visit
        FROM judged_steps
    )
),

visits AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        issue_id,
        visit,
        any(phase) AS phase,
        any(data_source) AS data_source,
        any(id_readable) AS id_readable,
        any(title) AS title,
        argMin(entity_id, event_order) AS entity_id,
        argMin(account_source_type, event_order) AS account_source_type,
        argMin(account_source_id, event_order) AS account_source_id,
        argMin(account_id, event_order) AS account_id,
        min(entered_at) AS entered_at,
        ifNull(max(left_at), toDateTime64(0, 3)) AS left_at,
        argMax(left_by_choice, event_order) AS left_by_choice
    FROM numbered_steps
    GROUP BY insight_tenant_id, insight_source_id, issue_id, visit
),

followed_visits AS (
    SELECT
        *,
        leadInFrame(phase, 1, '') OVER (
            PARTITION BY {{ issue_key }} ORDER BY visit
            ROWS BETWEEN CURRENT ROW AND 1 FOLLOWING
        ) AS next_phase,
        next_phase = 'work' AND left_by_choice AS sent_back
    FROM visits
)

SELECT
    insight_tenant_id,
    entity_id,
    account_source_type,
    account_source_id,
    account_id,
    insight_source_id,
    data_source,
    issue_id,
    id_readable,
    title,
    if(phase = 'closed', 'close', 'verification')                            AS stage,
    if(phase = 'closed', entered_at, left_at)                                AS outcome_at,
    toUInt8(sent_back AND (phase = 'verification' OR left_at <= entered_at + INTERVAL 14 DAY)) AS is_returned
FROM followed_visits
WHERE phase = 'closed'
   OR (phase = 'verification' AND (next_phase = 'closed' OR sent_back))
