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

-- One row per close of finished work and one per verification result. The
-- rules that decide which moves count are in schema.yml.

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
        coalesce(x.account_id, '') = ''
            AND (m.left_by = '' OR count() OVER (
                PARTITION BY m.insight_tenant_id, m.insight_source_id, m.project_key, m.status_id, m.left_by,
                             toStartOfMinute(m.left_at)
            ) < 5) AS left_by_choice
    FROM moves AS m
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
        max(left_at) AS left_at,
        argMax(left_by_choice, event_order) AS left_by_choice
    FROM (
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
    )
    GROUP BY insight_tenant_id, insight_source_id, issue_id, visit
),

followed_visits AS (
    SELECT
        *,
        leadInFrame(phase, 1, '') OVER (
            PARTITION BY {{ issue_key }} ORDER BY visit
            ROWS BETWEEN CURRENT ROW AND 1 FOLLOWING
        ) = 'work' AS back_to_work,
        leadInFrame(phase, 1, '') OVER (
            PARTITION BY {{ issue_key }} ORDER BY visit
            ROWS BETWEEN CURRENT ROW AND 1 FOLLOWING
        ) = 'closed' AS passed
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
    if(phase = 'closed', entered_at, assumeNotNull(left_at))                 AS outcome_at,
    toUInt8(back_to_work AND left_by_choice
        AND (phase = 'verification' OR left_at <= entered_at + INTERVAL 14 DAY)) AS is_returned
FROM followed_visits
WHERE phase = 'closed'
   OR (phase = 'verification' AND (passed OR (back_to_work AND left_by_choice)))
