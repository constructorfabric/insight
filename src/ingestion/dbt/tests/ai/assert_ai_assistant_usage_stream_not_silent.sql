{{ config(
    tags=['connector_quality', 'claude-team'],
    severity='warn',
    store_failures=true,
    meta={
        'title': 'A Claude Team instance that reads its roster also lands member activity reads',
        'domain': 'ai',
        'category': 'coverage',
        'tier': 'warn',
        'remediation': 'A row here is a connector instance that stored no claude_team_member_activity_org envelope in the seven days up to its newest claude_team_members read. Every sync reads the roster, so the instance is syncing. The known cause is authorisation: /api/organizations/{org}/analytics/activity/users answers 403 when the session the proxy holds is not an organisation Owner or Primary Owner, and the connector maps 403 to action: IGNORE, so the sync stays green while the stream yields nothing and chat and Cowork usage stops reaching the dashboards. Install a session key of an Owner or Primary Owner on the proxy, then re-sync. An organisation where nobody was active for seven days lands here too, since a day with no active member stores no envelope.'
    }
) }}

{#- A 403 leaves no read and no envelope, so the completeness check never sees it.
    The stream is judged against the roster, which every sync fills whatever the
    session may read, measured from the roster's newest read rather than from
    today, so an instance whose syncs stopped altogether is left to source
    freshness. A member activity relation not created yet is silence too. -#}
{%- set envelopes = load_relation(source('bronze_claude_team', 'claude_team_member_activity_org')) %}

WITH roster_reads AS (

    SELECT
        coalesce(insight_tenant_id, '')                 AS insight_tenant_id,
        coalesce(insight_source_id, '')                 AS insight_source_id,
        max(_airbyte_extracted_at)                      AS newest_roster_read
    FROM {{ source('bronze_claude_team', 'claude_team_members') }}
    GROUP BY insight_tenant_id, insight_source_id

),

envelope_reads AS (

{%- if envelopes %}
    SELECT
        coalesce(insight_tenant_id, '')                 AS insight_tenant_id,
        coalesce(insight_source_id, '')                 AS insight_source_id,
        max(_airbyte_extracted_at)                      AS newest_member_activity_read,
        toUInt8(1)                                      AS read_any
    FROM {{ envelopes }}
    GROUP BY insight_tenant_id, insight_source_id
{%- else %}
    SELECT
        ''                                              AS insight_tenant_id,
        ''                                              AS insight_source_id,
        CAST(NULL AS Nullable(DateTime64(3)))           AS newest_member_activity_read,
        toUInt8(0)                                      AS read_any
    WHERE 0
{%- endif %}

)

-- INVARIANT: read_any marks a joined envelope under either join_use_nulls setting.
SELECT
    r.insight_tenant_id                                 AS insight_tenant_id,
    r.insight_source_id                                 AS insight_source_id,
    r.newest_roster_read                                AS newest_roster_read,
    if(coalesce(e.read_any, 0) = 1, e.newest_member_activity_read, NULL) AS newest_member_activity_read
FROM roster_reads AS r
LEFT JOIN envelope_reads AS e
       ON e.insight_tenant_id = r.insight_tenant_id
      AND e.insight_source_id = r.insight_source_id
WHERE coalesce(e.read_any, 0) = 0
   OR e.newest_member_activity_read < r.newest_roster_read - INTERVAL 7 DAY
