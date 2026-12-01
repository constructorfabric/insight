{#- One row per read of a Claude Team member activity day: what its envelope pages
    and its member rows show, and the gate's verdict on it. A read is one sync
    (`_airbyte_meta.sync_id`) of one day on one instance.

    Only `admitted` reaches staging. In the order judged:
      unreferenced  member rows and no envelope
      incomplete    pages that do not run 1..n, a page that disagrees with itself
                    across retried attempts, or a last page with `has_more`
      moving        more than one `total` across the pages
      truncated     a page says `truncated`
      unidentified  a member row with neither account_uuid nor email
      mismatched    distinct members stored differ from the members the pages
                    returned

    A member is claude_team_member_identity(). `total` decides nothing: it can
    count accounts the vendor does not return. An unstable sort that repeats one
    member skips another, so for a fixed list the distinct members falling short
    of the pages' count is what shows it. -#}
{% macro claude_team_member_activity_reads() %}
{%- set member = claude_team_member_identity() %}
WITH envelope_pages AS (

    SELECT
        {{ bronze_tenant() }}                                       AS insight_tenant_id,
        coalesce(insight_source_id, '')                             AS insight_source_id,
        toDate(metric_date)                                         AS day,
        JSONExtractInt(_airbyte_meta, 'sync_id')                    AS read_id,
        toInt64OrNull(toString(page))                               AS page_number,
        min(toInt64OrNull(toString(total)))                         AS page_total_low,
        max(toInt64OrNull(toString(total)))                         AS page_total_high,
        min(toInt64OrNull(toString(members_returned)))              AS page_returned_low,
        max(toInt64OrNull(toString(members_returned)))              AS page_returned_high,
        countIf(total IS NULL OR members_returned IS NULL)          AS unreadable_rows,
        -- Bool, UInt8 or 'true'/'false' depending on destination typing; a missing flag fails closed.
        max(lower(ifNull(toString(has_more), 'true')) NOT IN ('false', '0'))  AS page_has_more,
        max(lower(ifNull(toString(truncated), 'true')) NOT IN ('false', '0')) AS page_truncated
    FROM {{ source('bronze_claude_team', 'claude_team_member_activity_org') }} FINAL
    WHERE metric_date IS NOT NULL
    GROUP BY insight_tenant_id, insight_source_id, day, read_id, page_number

),

envelope_reads AS (

    SELECT
        insight_tenant_id,
        insight_source_id,
        day,
        read_id,
        min(page_number)                                            AS first_page,
        max(page_number)                                            AS last_page,
        count()                                                     AS pages,
        countIf(page_number IS NULL
                OR unreadable_rows > 0
                OR page_returned_low != page_returned_high)         AS unreadable_pages,
        argMax(page_has_more, page_number)                          AS last_page_has_more,
        min(page_total_low)                                         AS read_total_low,
        max(page_total_high)                                        AS read_total_high,
        max(page_truncated)                                         AS read_truncated,
        sum(page_returned_high)                                     AS pages_returned,
        toUInt8(1)                                                  AS has_envelope
    FROM envelope_pages
    GROUP BY insight_tenant_id, insight_source_id, day, read_id

),

member_reads AS (

    SELECT
        {{ bronze_tenant() }}                                       AS insight_tenant_id,
        coalesce(insight_source_id, '')                             AS insight_source_id,
        toDate(metric_date)                                         AS day,
        JSONExtractInt(_airbyte_meta, 'sync_id')                    AS read_id,
        uniqExact({{ member }})                                     AS stored,
        countIf({{ member }} IS NULL)                               AS unidentified_rows,
        toUInt8(1)                                                  AS has_rows
    FROM {{ source('bronze_claude_team', 'claude_team_member_activity') }}
    WHERE metric_date IS NOT NULL
    GROUP BY insight_tenant_id, insight_source_id, day, read_id

),

candidates AS (

    SELECT insight_tenant_id, insight_source_id, day, read_id FROM envelope_reads
    UNION DISTINCT
    SELECT insight_tenant_id, insight_source_id, day, read_id FROM member_reads

)

-- INVARIANT: has_envelope and has_rows mark a joined side under either
-- join_use_nulls setting; every other column of a missing side is read through them.
SELECT
    c.insight_tenant_id                                             AS insight_tenant_id,
    c.insight_source_id                                             AS insight_source_id,
    c.day                                                           AS day,
    c.read_id                                                       AS read_id,
    if(coalesce(e.has_envelope, 0) = 1, e.read_total_high, NULL)    AS members_the_vendor_counted,
    if(coalesce(e.has_envelope, 0) = 1, e.pages_returned, NULL)     AS members_the_pages_returned,
    if(coalesce(m.has_rows, 0) = 1, m.stored, 0)                    AS members_the_read_stored,
    multiIf(
        coalesce(e.has_envelope, 0) = 0,                            'unreferenced',
        e.first_page != 1
            OR e.last_page != e.pages
            OR e.unreadable_pages > 0
            OR e.last_page_has_more = 1,                            'incomplete',
        e.read_total_low != e.read_total_high,                      'moving',
        e.read_truncated = 1,                                       'truncated',
        coalesce(m.has_rows, 0) = 1 AND m.unidentified_rows > 0,    'unidentified',
        if(coalesce(m.has_rows, 0) = 1, m.stored, 0) != e.pages_returned, 'mismatched',
        'admitted'
    )                                                               AS verdict
FROM candidates AS c
LEFT JOIN envelope_reads AS e
       ON e.insight_tenant_id = c.insight_tenant_id
      AND e.insight_source_id = c.insight_source_id
      AND e.day = c.day
      AND e.read_id = c.read_id
LEFT JOIN member_reads AS m
       ON m.insight_tenant_id = c.insight_tenant_id
      AND m.insight_source_id = c.insight_source_id
      AND m.day = c.day
      AND m.read_id = c.read_id
{% endmacro %}


{#- A member activity row's member: its account_uuid, else its lowercased trimmed
    email, NULL with neither. INVARIANT: the connector keys the bronze row on the
    same identity, so two members without a uuid never collapse into one row. -#}
{% macro claude_team_member_identity() -%}
coalesce(nullIf(trim(ifNull(account_uuid, '')), ''), nullIf(lower(trim(ifNull(email, ''))), ''))
{%- endmacro %}
