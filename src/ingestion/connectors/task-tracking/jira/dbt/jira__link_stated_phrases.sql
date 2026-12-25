{{ config(
    materialized='table',
    alias='jira__link_stated_phrases',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    settings={'allow_nullable_key': 1},
    query_settings={'join_use_nulls': 1},
    tags=['jira', 'staging']
) }}

-- Each changelog phrase that a link held between the same two issues states as
-- its own, with the held link it names. Read by `jira__link_occurrences`, which
-- reads it several times; a CTE there would be evaluated at each read.

WITH stated AS (
    SELECT
        p.insight_tenant_id                                           AS insight_tenant_id,
        p.insight_source_id                                           AS insight_source_id,
        p.issue_id                                                    AS issue_id,
        p.relation                                                    AS relation,
        p.target_ident                                                AS target_ident,
        min(h.occurrence_key)                                         AS occurrence_key,
        any(p.phrase_ops[1].3 = 'remove')                             AS held_before_phrase
    FROM {{ ref('jira__link_phrase_occurrences') }} AS p FINAL
    INNER JOIN {{ ref('jira__link_held_occurrences') }} AS h FINAL
        ON h.insight_tenant_id = p.insight_tenant_id
       AND h.insight_source_id = p.insight_source_id
       AND h.issue_id = p.issue_id
       AND h.kind = p.kind
       AND h.target_ident = p.target_ident
       AND h.relation = p.relation
    WHERE p.kind = 'issuelink'
    GROUP BY p.insight_tenant_id, p.insight_source_id, p.issue_id, p.relation, p.target_ident
)

SELECT
    CAST(concat(ifNull(insight_tenant_id, ''), '-', insight_source_id, '-', issue_id, '-', target_ident, '-', relation) AS String) AS unique_key,
    insight_tenant_id,
    insight_source_id,
    issue_id,
    relation,
    target_ident,
    occurrence_key,
    held_before_phrase,
    toUnixTimestamp64Milli(now64(3))                                  AS _version
FROM stated
