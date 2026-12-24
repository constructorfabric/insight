{{ config(
    materialized='table',
    alias='jira__link_occurrences',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    settings={'allow_nullable_key': 1},
    query_settings={
        'join_use_nulls': 1,
        'join_algorithm': 'hash',
    },
    tags=['jira', 'staging']
) }}

-- WORKAROUND: inlined CTEs make this statement about thirty joins; `parallel_hash`
-- preallocates a table per thread for each, GiBs on empty input, so `hash` it is.

-- Every Jira link occurrence an issue has had, with the changelog operations
-- that opened and closed it and whether it was held before them. Read by
-- `jira__task_links`, which folds the operations into intervals.
--
-- An occurrence is one link of one type from one issue to one linked issue:
-- "blocks PROJ-2" and "relates to PROJ-2" are two. The changelog names a link's
-- type only by the phrase the type had that day, and a type can be reworded, so
-- a phrase is resolved to the type's immutable id: the link held between the
-- same two issues first, then the type the phrase has been seen to mean. A
-- phrase that resolves to no type keeps its occurrence apart by the phrase.
--
-- `target_ident` is the linked issue's immutable id: the snapshot states it,
-- and a changelog key resolves through `jira__issue_key_ids`. A key that
-- resolves to nothing keeps the occurrence apart by the key.

WITH phrase_occurrences AS (
    SELECT
        insight_tenant_id, insight_source_id, issue_id, kind, relation, target_ident, issue_key,
        target_id, target_key, phrase_ops
    FROM {{ ref('jira__link_phrase_occurrences') }} FINAL
),

held_occurrences AS (
    SELECT
        insight_tenant_id, insight_source_id, issue_id, kind, relation, occurrence_key, target_ident,
        issue_key, resolved_id, target_key, extracted_at
    FROM {{ ref('jira__link_held_occurrences') }} FINAL
),

-- A phrase the link held between the same two issues states as its own.
stated AS (
    SELECT
        p.insight_tenant_id                                                   AS insight_tenant_id,
        p.insight_source_id                                           AS insight_source_id,
        p.issue_id                                                    AS issue_id,
        p.relation                                                    AS relation,
        p.target_ident                                                AS target_ident,
        min(h.occurrence_key)                                         AS occurrence_key,
        any(p.phrase_ops[1].3 = 'remove')                             AS held_before_phrase
    FROM phrase_occurrences AS p
    INNER JOIN held_occurrences AS h
        ON h.insight_tenant_id = p.insight_tenant_id
       AND h.insight_source_id = p.insight_source_id
       AND h.issue_id = p.issue_id
       AND h.kind = p.kind
       AND h.target_ident = p.target_ident
       AND h.relation = p.relation
    WHERE p.kind = 'issuelink'
    GROUP BY p.insight_tenant_id, p.insight_source_id, p.issue_id, p.relation, p.target_ident
),

-- Between two issues, the phrases still added at their last event that no held
-- link states, and the held links no phrase opened: unstated, or stated by a
-- phrase whose first event removed it. One of each is that link under a phrase
-- its type has since dropped.
open_unstated AS (
    SELECT
        p.insight_tenant_id                                                   AS insight_tenant_id,
        p.insight_source_id                                           AS insight_source_id,
        p.issue_id                                                    AS issue_id,
        p.target_ident                                                AS target_ident,
        groupArray(p.relation)                                        AS phrases
    FROM phrase_occurrences AS p
    LEFT ANTI JOIN stated AS s
        ON s.insight_tenant_id = p.insight_tenant_id
       AND s.insight_source_id = p.insight_source_id
       AND s.issue_id = p.issue_id
       AND s.relation = p.relation
       AND s.target_ident = p.target_ident
    WHERE p.kind = 'issuelink'
      AND p.phrase_ops[-1].3 = 'add'
    GROUP BY p.insight_tenant_id, p.insight_source_id, p.issue_id, p.target_ident
),

unclaimed_held AS (
    SELECT
        h.insight_tenant_id                                                   AS insight_tenant_id,
        h.insight_source_id                                           AS insight_source_id,
        h.issue_id                                                    AS issue_id,
        h.target_ident                                                AS target_ident,
        groupArray(h.occurrence_key)                                  AS occurrence_keys
    FROM held_occurrences AS h
    LEFT ANTI JOIN (SELECT * FROM stated WHERE NOT held_before_phrase) AS s
        ON s.insight_tenant_id = h.insight_tenant_id
       AND s.insight_source_id = h.insight_source_id
       AND s.issue_id = h.issue_id
       AND s.target_ident = h.target_ident
       AND s.occurrence_key = h.occurrence_key
    WHERE h.kind = 'issuelink'
    GROUP BY h.insight_tenant_id, h.insight_source_id, h.issue_id, h.target_ident
),

paired AS (
    SELECT
        o.insight_tenant_id                                                   AS insight_tenant_id,
        o.insight_source_id                                           AS insight_source_id,
        o.issue_id                                                    AS issue_id,
        o.target_ident                                                AS target_ident,
        o.phrases[1]                                                  AS relation,
        u.occurrence_keys[1]                                          AS occurrence_key
    FROM open_unstated AS o
    INNER JOIN unclaimed_held AS u
        ON u.insight_tenant_id = o.insight_tenant_id
       AND u.insight_source_id = o.insight_source_id
       AND u.issue_id = o.issue_id
       AND u.target_ident = o.target_ident
    WHERE length(o.phrases) = 1
      AND length(u.occurrence_keys) = 1
),

matched AS (
    SELECT insight_tenant_id, insight_source_id, issue_id, relation, target_ident, occurrence_key FROM stated
    UNION ALL
    SELECT insight_tenant_id, insight_source_id, issue_id, relation, target_ident, occurrence_key FROM paired
),

-- Every type a phrase has been seen to mean, most often first: the phrases the
-- held links state, and the dropped ones matched to a held link above.
phrase_meanings AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        relation,
        arrayMap(m -> m.2, arraySort(m -> (-toInt64(m.1), m.2),
                                     groupArray((seen, occurrence_key)))) AS occurrence_keys
    FROM (
        SELECT insight_tenant_id, insight_source_id, relation, occurrence_key, count() AS seen
        FROM (
            SELECT insight_tenant_id, insight_source_id, relation, occurrence_key FROM held_occurrences WHERE kind = 'issuelink'
            UNION ALL
            SELECT insight_tenant_id, insight_source_id, relation, occurrence_key FROM paired
        )
        GROUP BY insight_tenant_id, insight_source_id, relation, occurrence_key
    )
    GROUP BY insight_tenant_id, insight_source_id, relation
),

phrase_candidates AS (
    SELECT
        p.insight_tenant_id                                                   AS insight_tenant_id,
        p.insight_source_id                                           AS insight_source_id,
        p.issue_id                                                    AS issue_id,
        p.kind                                                        AS kind,
        p.relation                                                    AS relation,
        p.target_ident                                                AS target_ident,
        p.issue_key                                                   AS issue_key,
        p.target_id                                                   AS target_id,
        p.target_key                                                  AS target_key,
        p.phrase_ops                                                  AS phrase_ops,
        COALESCE(m.occurrence_key, '')                                AS matched_key,
        pm.occurrence_keys                                            AS meanings
    FROM phrase_occurrences AS p
    LEFT JOIN matched AS m
        ON m.insight_tenant_id = p.insight_tenant_id
       AND m.insight_source_id = p.insight_source_id
       AND m.issue_id = p.issue_id
       AND m.relation = p.relation
       AND m.target_ident = p.target_ident
    LEFT JOIN phrase_meanings AS pm
        ON pm.insight_tenant_id = p.insight_tenant_id
       AND pm.insight_source_id = p.insight_source_id
       AND pm.relation = p.relation
),

-- The types known between two issues: the links held there and the phrases
-- that resolve without a choice.
pair_keys AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        issue_id,
        target_ident,
        groupUniqArray(occurrence_key)                                AS occurrence_keys
    FROM (
        SELECT insight_tenant_id, insight_source_id, issue_id, target_ident, occurrence_key
        FROM held_occurrences
        WHERE kind = 'issuelink'

        UNION ALL

        SELECT insight_tenant_id, insight_source_id, issue_id, target_ident, if(matched_key != '', matched_key, meanings[1])
        FROM phrase_candidates
        WHERE kind = 'issuelink'
          AND (matched_key != '' OR length(meanings) = 1)
    )
    GROUP BY insight_tenant_id, insight_source_id, issue_id, target_ident
),

-- A phrase's type: the held link it was matched to; else, of the types the
-- phrase has meant, one already known between the same two issues; else the
-- one it means most often.
keyed_phrases AS (
    SELECT
        c.insight_tenant_id                                                   AS insight_tenant_id,
        c.insight_source_id                                           AS insight_source_id,
        c.issue_id                                                    AS issue_id,
        c.kind                                                        AS kind,
        c.target_ident                                                AS target_ident,
        c.issue_key                                                   AS issue_key,
        c.target_id                                                   AS target_id,
        c.target_key                                                  AS target_key,
        c.phrase_ops                                                  AS phrase_ops,
        arrayFilter(k -> has(pk.occurrence_keys, k), c.meanings)      AS meanings_here,
        multiIf(
            c.kind = 'parent',      'parent',
            c.matched_key != '',    c.matched_key,
            notEmpty(meanings_here), meanings_here[1],
            notEmpty(c.meanings),   c.meanings[1],
            concat('phrase:', c.relation)
        )                                                             AS occurrence_key
    FROM phrase_candidates AS c
    LEFT JOIN pair_keys AS pk
        ON pk.insight_tenant_id = c.insight_tenant_id
       AND pk.insight_source_id = c.insight_source_id
       AND pk.issue_id = c.issue_id
       AND pk.target_ident = c.target_ident
),

-- An occurrence's identity, and its operations in the order they happened,
-- whichever phrase logged them. One entry that removes and adds the same link
-- ("from X to X") leaves it held: its removal sorts first.
occurrence_operations AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        issue_id,
        kind,
        occurrence_key,
        target_ident,
        argMax(issue_key, phrase_ops[-1].1)                           AS issue_key,
        any(target_id)                                                AS target_id,
        argMax(target_key, phrase_ops[-1].1)                          AS target_key,
        arraySort(o -> (o.1, o.2, o.3 = 'add'), arrayFlatten(groupArray(phrase_ops))) AS ops
    FROM keyed_phrases
    GROUP BY insight_tenant_id, insight_source_id, issue_id, kind, occurrence_key, target_ident
),

-- Every occurrence, with its operations (none when only the snapshot holds it)
-- and whether it was held before them.
--
-- The state after an operation is the operation itself: present after an add,
-- absent after a remove. An occurrence was held before its first operation
-- when that operation removed it, and before every operation when it has none.
-- An add while present and a remove while absent repeat what is already true.
occurrences AS (
    SELECT
        CAST(COALESCE(o.insight_tenant_id, h.insight_tenant_id) AS String)            AS insight_tenant_id,
        COALESCE(o.insight_source_id, h.insight_source_id)            AS insight_source_id,
        COALESCE(o.issue_id, h.issue_id)                              AS issue_id,
        COALESCE(o.kind, h.kind)                                      AS kind,
        COALESCE(o.occurrence_key, h.occurrence_key, '')              AS occurrence_key,
        if(startsWith(occurrence_key, 'type:'), splitByChar(':', occurrence_key)[2], '') AS type_id,
        if(startsWith(occurrence_key, 'type:'), splitByChar(':', occurrence_key)[3], '') AS direction,
        if(startsWith(occurrence_key, 'phrase:'), substring(occurrence_key, 8), '')     AS phrase,
        COALESCE(o.target_ident, h.target_ident)                      AS target_ident,
        COALESCE(nullIf(h.issue_key, ''), o.issue_key, '')            AS issue_key,
        COALESCE(nullIf(o.target_id, ''), nullIf(h.resolved_id, ''), '') AS target_id,
        COALESCE(nullIf(h.target_key, ''), o.target_key, '')          AS target_key,
        COALESCE(o.ops, [])                                           AS ops,
        h.extracted_at                                                AS held_extracted_at,
        empty(ops) OR ops[1].3 = 'remove'                             AS held_before
    FROM occurrence_operations AS o
    FULL OUTER JOIN held_occurrences AS h
        ON h.insight_tenant_id = o.insight_tenant_id
       AND h.insight_source_id = o.insight_source_id
       AND h.issue_id = o.issue_id
       AND h.kind = o.kind
       AND h.occurrence_key = o.occurrence_key
       AND h.target_ident = o.target_ident
)

SELECT
    CAST(concat(
        ifNull(insight_tenant_id, ''), '-', insight_source_id, '-', issue_id, '-', kind, '-', occurrence_key, '-', target_ident
    ) AS String)                                                      AS unique_key,
    insight_tenant_id,
    insight_source_id,
    issue_id,
    kind,
    occurrence_key,
    type_id,
    direction,
    phrase,
    target_ident,
    issue_key,
    target_id,
    target_key,
    ops,
    held_extracted_at,
    held_before,
    toUnixTimestamp64Milli(now64(3))                                  AS _version
FROM occurrences
