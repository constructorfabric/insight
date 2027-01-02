{{ config(
    materialized='table',
    engine=insight_engine('ReplacingMergeTree'),
    order_by=['unique_key'],
    schema='staging',
    tags=['github']
) }}

-- The timeline events of the issues in `github__task_history_issues`, each
-- mapped onto (field_id, value). One row per (issue row, event).
-- INVARIANT: a table, not a CTE or an ephemeral model. ClickHouse inlines a CTE
-- at each reference, and `github__task_field_history` reads these events at
-- many places.
-- INVARIANT: `bronze_gap` judges a model by the bronze it reads itself. This
-- line builds the model whenever bronze issues hold rows.
-- depends_on: {{ source('bronze_github', 'issues') }}

WITH
-- Every timeline event mapped onto (field_id, value). `field_id` is the
-- vendor's name for the thing that changed: GitHub names an event after the
-- change, not after the field, so the event type is what carries it.
events AS (
    SELECT
        {{ bronze_tenant('e.insight_tenant_id') }} AS insight_tenant_id,
        e.insight_source_id                                             AS insight_source_id,
        e.repo_full_name                                        AS repo_full_name,
        e.item_number                                           AS number,
        e.event_id                                              AS event_id,
        parseDateTimeBestEffortOrNull(e.event_at)               AS event_at,
        toString(e.actor_id)                                    AS actor_id,
        multiIf(
            e.event_type IN ('ClosedEvent', 'ReopenedEvent'),          'state',
            e.event_type IN ('AssignedEvent', 'UnassignedEvent'),      'assignees',
            e.event_type = 'IssueTypeChangedEvent',                    'type',
            e.event_type = 'IssueFieldChangedEvent',                   COALESCE(e.field_id, ''),
            -- A board's status is its OWN field, never the issue's `state`.
            -- Every board defines its own, so the board IS the field identity:
            -- the event says "on board X, status went A to B" and names no
            -- field object. Deriving which ProjectV2 field object it was would
            -- mean guessing; the board is stated and sufficient.
            e.event_type IN ('ProjectV2ItemStatusChangedEvent', 'RemovedFromProjectV2Event'),
                if(COALESCE(e.project_id, '') = '', '', concat('project_status:', e.project_id)),
            ''
        )                                                       AS field_id,
        multiIf(
            e.event_type = 'ClosedEvent',   concat('closed:', lower(COALESCE(e.state_reason, ''))),
            e.event_type = 'ReopenedEvent', 'open',
            e.event_type = 'AssignedEvent', toString(e.target_id),
            -- Removing an assignee states no remaining owner. An empty value
            -- reaches gold as an unresolvable account and correctly leaves the
            -- issue unattributed; see the design's assignee limitation.
            e.event_type = 'UnassignedEvent', '',
            e.event_type = 'IssueTypeChangedEvent', COALESCE(e.new_value_id, ''),
            e.event_type = 'IssueFieldChangedEvent', COALESCE(e.new_value, ''),
            -- The value key carries the board too. `class_task_statuses.status_id`
            -- is unique per source and gold joins it to this column, so a bare
            -- column name would collapse two boards' same-named columns into
            -- one dimension row — and board option identifiers are inherited
            -- from a template, so they collide as well. Lower-cased because a
            -- board states its own casing and two spellings are one column.
            e.event_type = 'ProjectV2ItemStatusChangedEvent',
                if(COALESCE(e.new_value, '') = '', '',
                   concat(COALESCE(e.project_id, ''), ':', lower(e.new_value))),
            -- The card left the board, so the board's status column holds
            -- nothing for this issue any more. Without this row the last
            -- status stands open forever and the issue reads as still sitting
            -- in it — on a board it is no longer on. Empty is the same way
            -- `UnassignedEvent` states "no owner remains".
            e.event_type = 'RemovedFromProjectV2Event', '',
            ''
        )                                                       AS value_id,
        multiIf(
            e.event_type = 'IssueTypeChangedEvent', COALESCE(e.new_value, ''),
            e.event_type = 'AssignedEvent',         COALESCE(e.target_login, ''),
            COALESCE(e.new_value, '')
        )                                                       AS value_display,
        multiIf(
            e.event_type = 'ClosedEvent',           'open',
            e.event_type = 'ReopenedEvent',         concat('closed:', lower(COALESCE(e.state_reason, ''))),
            e.event_type = 'IssueTypeChangedEvent', COALESCE(e.prev_value_id, ''),
            -- The first status event of a card states an empty previous value,
            -- which must stay empty: `initial_values` reads it as the value at
            -- creation and a composed key over nothing is not a value.
            e.event_type = 'ProjectV2ItemStatusChangedEvent',
                if(COALESCE(e.prev_value, '') = '', '',
                   concat(COALESCE(e.project_id, ''), ':', lower(e.prev_value))),
            COALESCE(e.prev_value, '')
        )                                                       AS prev_value_id,
        e._airbyte_extracted_at                                 AS _airbyte_extracted_at
    FROM {{ source('bronze_github', 'issue_timeline_events') }} AS e FINAL
    WHERE e.event_type IN (
        'ClosedEvent', 'ReopenedEvent', 'AssignedEvent', 'UnassignedEvent',
        'IssueTypeChangedEvent', 'IssueFieldChangedEvent',
        'ProjectV2ItemStatusChangedEvent', 'RemovedFromProjectV2Event'
    )
),

scoped_events AS (
    SELECT
        i.insight_tenant_id                                             AS insight_tenant_id,
        i.insight_source_id                                             AS insight_source_id,
        i.issue_id                                              AS issue_id,
        i.id_readable                                           AS id_readable,
        ev.event_id                                             AS event_id,
        ev.event_at                                             AS event_at,
        ev.actor_id                                             AS actor_id,
        ev.field_id                                             AS field_id,
        ev.value_id                                             AS value_id,
        ev.value_display                                        AS value_display,
        ev.prev_value_id                                        AS prev_value_id,
        ev._airbyte_extracted_at                                AS _airbyte_extracted_at
    FROM events AS ev
    INNER JOIN {{ ref('github__task_history_issues') }} AS i FINAL
        ON i.insight_tenant_id = ev.insight_tenant_id
        AND i.insight_source_id = ev.insight_source_id
        AND i.repo_full_name = ev.repo_full_name
        AND i.number = ev.number
    WHERE ev.field_id != '' AND ev.event_at IS NOT NULL
)

SELECT
    CAST(concat(insight_tenant_id, '-', insight_source_id, '-', issue_id, '-', event_id, '-', id_readable) AS String)  AS unique_key,
    insight_tenant_id,
    insight_source_id,
    issue_id,
    id_readable,
    event_id,
    event_at,
    actor_id,
    field_id,
    value_id,
    value_display,
    prev_value_id,
    _airbyte_extracted_at
FROM scoped_events
