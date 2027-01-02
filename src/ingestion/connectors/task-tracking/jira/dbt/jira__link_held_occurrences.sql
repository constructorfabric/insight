{{ config(
    materialized='table',
    alias='jira__link_held_occurrences',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    settings={'allow_nullable_key': 1},
    query_settings={'join_use_nulls': 1},
    tags=['jira', 'staging']
) }}

-- Each link and parent an issue holds now, as the occurrence it is: keyed by
-- its type's immutable id and direction, and its linked issue by immutable id
-- where the key resolves. Read by `jira__link_occurrences`, which reads it
-- several times; a CTE there would be evaluated at each read.

WITH key_ids AS (
    SELECT insight_tenant_id, insight_source_id, issue_key, issue_id
    FROM {{ ref('jira__issue_key_ids') }} FINAL
),

held_now AS (
    SELECT
        insight_tenant_id, insight_source_id, issue_id, id_readable, kind, link_id, type_id, direction,
        relation, target_id, target_key, extracted_at
    FROM {{ ref('jira__issue_link_snapshot') }} FINAL
),

held_occurrences AS (
    SELECT
        h.insight_tenant_id                                           AS insight_tenant_id,
        h.insight_source_id                                           AS insight_source_id,
        h.issue_id                                                    AS issue_id,
        h.kind                                                        AS kind,
        h.link_id                                                     AS link_id,
        h.relation                                                    AS relation,
        if(h.kind = 'parent', 'parent', concat('type:', h.type_id, ':', h.direction)) AS occurrence_key,
        if(resolved_id != '', resolved_id, h.target_key)              AS target_ident,
        h.id_readable                                                 AS issue_key,
        COALESCE(nullIf(h.target_id, ''), nullIf(COALESCE(k.issue_id, ''), ''), '') AS resolved_id,
        h.target_id                                                   AS target_id,
        h.target_key                                                  AS target_key,
        h.extracted_at                                                AS extracted_at
    FROM held_now AS h
    LEFT JOIN key_ids AS k
        ON k.insight_tenant_id = h.insight_tenant_id
       AND k.insight_source_id = h.insight_source_id
       AND k.issue_key = h.target_key
)

SELECT
    CAST(concat(ifNull(insight_tenant_id, ''), '-', insight_source_id, '-', issue_id, '-', kind, '-', link_id, '-', target_id, '-', target_key) AS String) AS unique_key,
    insight_tenant_id,
    insight_source_id,
    issue_id,
    kind,
    relation,
    occurrence_key,
    target_ident,
    issue_key,
    resolved_id,
    target_key,
    extracted_at,
    toUnixTimestamp64Milli(now64(3))                                  AS _version
FROM held_occurrences
