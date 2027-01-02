{{ config(
    tags=['connector_quality', 'claude-team'],
    severity='warn',
    store_failures=true,
    meta={
        'title': 'every Claude Team chat and Cowork day has a read whose page walk was proven whole',
        'domain': 'ai',
        'category': 'completeness',
        'tier': 'error',
        'remediation': 'A row here is a Claude Team chat and Cowork day no read of which was admitted, so the day serves nothing; the verdict names what its newest read showed. unreferenced: member rows and no envelope, a read the envelope stream did not repeat. incomplete: the envelope pages do not run 1..n ending on has_more false, so a page failed or was refused part way through the walk. moving: the pages reported different totals, so the list changed during the walk. truncated: a page said truncated. unidentified: a member row had neither account_uuid nor email, so a repeated member cannot be told apart. mismatched: the distinct members stored differ from the members the pages returned, so the unstable one-day sort repeated one member and skipped another (#3172), or the two streams walked different lists. The next scheduled sync re-reads the last three days and the row clears once a read is admitted; a day outside that window needs a re-sync from a start_date before it. A vendor shortfall on a served day is assert_ai_assistant_usage_vendor_counts_are_served, not this check.'
    }
) }}

{#- Judges reads exactly as the gate in claude_team__ai_assistant_usage does, so a
    day is reported only when no read of it was admitted. -#}

WITH reads AS (

    {{ claude_team_member_activity_reads() }}

),

days AS (

    SELECT
        insight_tenant_id,
        insight_source_id,
        day,
        max(read_id)                                    AS newest_read,
        max(verdict = 'admitted')                       AS any_admitted
    FROM reads
    GROUP BY insight_tenant_id, insight_source_id, day

)

SELECT
    r.insight_tenant_id                                 AS insight_tenant_id,
    r.insight_source_id                                 AS insight_source_id,
    r.day                                               AS day,
    r.read_id                                           AS read_id,
    r.members_the_pages_returned                        AS members_the_pages_returned,
    r.members_the_read_stored                           AS members_the_read_stored,
    r.members_the_vendor_counted                        AS members_the_vendor_counted,
    r.verdict                                           AS verdict
FROM days AS d
INNER JOIN reads AS r
        ON r.insight_tenant_id = d.insight_tenant_id
       AND r.insight_source_id = d.insight_source_id
       AND r.day = d.day
       AND r.read_id = d.newest_read
WHERE d.any_admitted = 0
