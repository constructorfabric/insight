{{ config(
    tags=['connector_quality', 'claude-team'],
    severity='warn',
    store_failures=true,
    meta={
        'title': 'a served Claude Team chat and Cowork day serves every member the vendor counted for it',
        'domain': 'ai',
        'category': 'completeness',
        'tier': 'info',
        'remediation': 'A row here is a served Claude Team chat and Cowork day whose members fall short of the total in its newest admitted read. The vendor counts accounts it does not return, most likely members who have left, and a member returned without an email cannot be attributed. The page walk was whole, so nothing in the connector can fix it and the day is served as it is; the row records the gap. A day whose newest admitted read returns no one while an older admitted read still serves its members is not a shortfall, since those members stay served. A day with no admitted read is assert_ai_assistant_usage_read_was_complete.'
    }
) }}

{#- Judged against what the day serves: staging serves each member from the
    newest admitted read that holds them, so the day serves every member any of
    its admitted reads returned with an email. -#}

WITH reads AS (

    {{ claude_team_member_activity_reads() }}

),

admitted_reads AS (

    SELECT
        insight_tenant_id,
        insight_source_id,
        day,
        read_id,
        members_the_vendor_counted
    FROM reads
    WHERE verdict = 'admitted'

),

counted AS (

    SELECT
        insight_tenant_id,
        insight_source_id,
        day,
        max(read_id)                                    AS newest_admitted_read,
        argMax(members_the_vendor_counted, read_id)     AS members_the_vendor_counted
    FROM admitted_reads
    GROUP BY insight_tenant_id, insight_source_id, day

),

served AS (

    SELECT
        {{ bronze_tenant() }}                           AS insight_tenant_id,
        coalesce(insight_source_id, '')                 AS insight_source_id,
        toDate(metric_date)                             AS day,
        uniqExactIf({{ claude_team_member_identity() }},
                    trim(ifNull(email, '')) != '')      AS members_served,
        toUInt8(1)                                      AS has_rows
    FROM {{ source('bronze_claude_team', 'claude_team_member_activity') }}
    WHERE metric_date IS NOT NULL
      AND ({{ bronze_tenant() }},
           coalesce(insight_source_id, ''),
           toDate(metric_date),
           JSONExtractInt(_airbyte_meta, 'sync_id')) IN (
              SELECT insight_tenant_id, insight_source_id, day, read_id FROM admitted_reads
          )
    GROUP BY insight_tenant_id, insight_source_id, day

)

-- INVARIANT: has_rows marks a joined day under either join_use_nulls setting.
SELECT
    c.insight_tenant_id                                 AS insight_tenant_id,
    c.insight_source_id                                 AS insight_source_id,
    c.day                                               AS day,
    c.newest_admitted_read                              AS newest_admitted_read,
    if(coalesce(s.has_rows, 0) = 1, s.members_served, 0) AS members_served,
    c.members_the_vendor_counted                        AS members_the_vendor_counted
FROM counted AS c
LEFT JOIN served AS s
       ON s.insight_tenant_id = c.insight_tenant_id
      AND s.insight_source_id = c.insight_source_id
      AND s.day = c.day
WHERE c.members_the_vendor_counted > if(coalesce(s.has_rows, 0) = 1, s.members_served, 0)
