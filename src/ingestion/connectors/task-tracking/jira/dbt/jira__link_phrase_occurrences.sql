{{ config(
    materialized='table',
    alias='jira__link_phrase_occurrences',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    settings={'allow_nullable_key': 1},
    query_settings={'join_use_nulls': 1},
    tags=['jira', 'staging']
) }}

-- The changelog operations each phrase logged against one linked issue, in
-- order, with the linked issue named by its immutable id where the key
-- resolves. Read by `jira__link_occurrences`, which reads it several times; a
-- CTE there would be evaluated at each read.

WITH key_ids AS (
    SELECT insight_tenant_id, insight_source_id, issue_key, issue_id
    FROM {{ ref('jira__issue_key_ids') }} FINAL
),

-- The fields an epic's children name it in. Before Jira made the epic the
-- issue's `parent`, it was set through this field, and its changelog items name
-- the epic by id and key exactly as a parent change does.
epic_link_fields AS (
    SELECT DISTINCT
        {{ bronze_tenant() }}                                         AS insight_tenant_id,
        CAST(insight_source_id AS String)                             AS insight_source_id,
        field_id
    FROM {{ source('bronze_jira', 'jira_fields') }} FINAL
    WHERE schema_custom = 'com.pyxis.greenhopper.jira:gh-epic-link'
),

link_items AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        assumeNotNull(jira_id)                                        AS issue_id,
        id_readable                                                   AS issue_key,
        changelog_id,
        created_at                                                    AS event_at,
        author_account_id                                             AS author_id,
        extracted_at,
        if(COALESCE(value_to, value_to_string, '') != '', 'add', 'remove') AS action,
        if(action = 'add', COALESCE(value_to, ''), COALESCE(value_from, ''))               AS target_key,
        if(action = 'add', COALESCE(value_to_string, ''), COALESCE(value_from_string, '')) AS sentence
    FROM {{ ref('jira__changelog_items') }}
    WHERE field_id = 'issuelinks'
      AND jira_id IS NOT NULL
),

-- One operation per element an event added or removed. A remote link is logged
-- in `issuelinks` under its own all-digit id and is no issue link (FIELD-
-- HISTORY-IN-DBT.md §3.7). A parent change removes the old parent and adds the
-- new one, each named by id with its key of the time; an Epic Link change is
-- one too.
operations AS (
    SELECT
        insight_tenant_id, insight_source_id, issue_id, issue_key, changelog_id, event_at, author_id, extracted_at,
        action,
        'issuelink'                                                   AS kind,
        {{ jira_link_relation('sentence', 'target_key') }}            AS relation,
        ''                                                            AS target_id,
        target_key
    FROM link_items
    WHERE target_key != ''
      AND NOT match(target_key, '^[0-9]+$')

    UNION ALL

    SELECT
        insight_tenant_id,
        insight_source_id,
        assumeNotNull(jira_id)                                        AS issue_id,
        id_readable                                                   AS issue_key,
        changelog_id,
        created_at                                                    AS event_at,
        author_account_id                                             AS author_id,
        extracted_at,
        side.1                                                        AS action,
        'parent'                                                      AS kind,
        'parent'                                                      AS relation,
        side.2                                                        AS target_id,
        side.3                                                        AS target_key
    FROM {{ ref('jira__changelog_items') }}
    ARRAY JOIN [
        ('remove', COALESCE(value_from, ''), COALESCE(value_from_string, '')),
        ('add', COALESCE(value_to, ''), COALESCE(value_to_string, ''))
    ] AS side
    WHERE (field_id = 'parent'
           OR (insight_tenant_id, insight_source_id, field_id) IN (SELECT insight_tenant_id, insight_source_id, field_id FROM epic_link_fields))
      AND jira_id IS NOT NULL
      AND (side.2 != '' OR side.3 != '')
),

resolved_operations AS (
    SELECT
        o.* EXCEPT (target_id),
        COALESCE(nullIf(o.target_id, ''), nullIf(COALESCE(k.issue_id, ''), ''), '') AS resolved_id,
        resolved_id                                                   AS target_id,
        if(resolved_id != '', resolved_id, o.target_key)              AS target_ident
    FROM operations AS o
    LEFT JOIN key_ids AS k
        ON k.insight_tenant_id = o.insight_tenant_id
       AND k.insight_source_id = o.insight_source_id
       AND k.issue_key = o.target_key
),

phrase_occurrences AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        issue_id,
        kind,
        relation,
        target_ident,
        argMax(issue_key, (event_at, toUInt64OrZero(changelog_id)))   AS issue_key,
        any(target_id)                                                AS target_id,
        argMax(target_key, (event_at, toUInt64OrZero(changelog_id)))  AS target_key,
        arraySort(o -> (o.1, o.2, o.3 = 'add'),
                  groupArray((event_at, toUInt64OrZero(changelog_id), action, author_id,
                              changelog_id, extracted_at)))           AS phrase_ops
    FROM resolved_operations
    GROUP BY insight_tenant_id, insight_source_id, issue_id, kind, relation, target_ident
)

-- INVARIANT: the phrase is free text and comes last, so a '-' in it cannot
-- make two occurrences share a key.
SELECT
    CAST(concat(ifNull(insight_tenant_id, ''), '-', insight_source_id, '-', issue_id, '-', kind, '-', target_ident, '-', relation) AS String) AS unique_key,
    insight_tenant_id,
    insight_source_id,
    issue_id,
    kind,
    relation,
    target_ident,
    issue_key,
    target_id,
    target_key,
    phrase_ops,
    toUnixTimestamp64Milli(now64(3))                                  AS _version
FROM phrase_occurrences
