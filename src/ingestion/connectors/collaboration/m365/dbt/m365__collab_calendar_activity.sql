{{ config(
    materialized='table',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    settings={'allow_nullable_key': 1},
    schema='staging',
    tags=['outlook-calendar', 'm365', 'silver:class_collab_calendar_activity']
) }}

{#- INVARIANT: the source is optional_bronze, so the run planner keeps this model while no
    calendar was read; the model itself must build when the table is absent. Tagged m365 too:
    gold's collab evidence reads the class it feeds, so an m365 sync without calendars builds it. -#}
{%- set events_source = source('bronze_m365', 'calendar_events') %}
{%- set events = adapter.get_relation(database=none, schema=events_source.schema, identifier=events_source.identifier) %}

WITH
bronze_rows AS (
    {%- if events %}
    SELECT
        {{ bronze_tenant() }} AS insight_tenant_id,
        insight_source_id,
        kind,
        user_id,
        userPrincipalName,
        round_id,
        range_start,
        range_end,
        read_on,
        type,
        start_time,
        end_time,
        response,
        other_invitees,
        showAs,
        isCancelled,
        isAllDay
    FROM {{ events }} FINAL
    {%- else %}
    -- WORKAROUND: the destination creates this table on the first sync of outlook-calendar.
    SELECT
        '' AS insight_tenant_id,
        CAST(NULL AS Nullable(String)) AS insight_source_id,
        CAST(NULL AS Nullable(String)) AS kind,
        CAST(NULL AS Nullable(String)) AS user_id,
        CAST(NULL AS Nullable(String)) AS userPrincipalName,
        CAST(NULL AS Nullable(String)) AS round_id,
        CAST(NULL AS Nullable(String)) AS range_start,
        CAST(NULL AS Nullable(String)) AS range_end,
        CAST(NULL AS Nullable(String)) AS read_on,
        CAST(NULL AS Nullable(String)) AS type,
        CAST(NULL AS Nullable(String)) AS start_time,
        CAST(NULL AS Nullable(String)) AS end_time,
        CAST(NULL AS Nullable(String)) AS response,
        CAST(NULL AS Nullable(Int64)) AS other_invitees,
        CAST(NULL AS Nullable(String)) AS showAs,
        CAST(NULL AS Nullable(Bool)) AS isCancelled,
        CAST(NULL AS Nullable(Bool)) AS isAllDay
    WHERE 0
    {%- endif %}
),

completed_reads AS (
    -- INVARIANT: a round counts only once its full read finished, which writes its `read` row;
    -- it speaks for the finished days of its range up to its newest read.
    SELECT
        insight_tenant_id,
        insight_source_id,
        assumeNotNull(user_id) AS mailbox_id,
        assumeNotNull(round_id) AS round_id,
        lower(userPrincipalName) AS person_key,
        userPrincipalName AS email,
        assumeNotNull(toDateOrNull(range_start)) AS covered_from,
        least(assumeNotNull(toDateOrNull(range_end)), assumeNotNull(toDateOrNull(read_on))) AS covered_until
    FROM bronze_rows
    WHERE kind = 'read'
      AND user_id IS NOT NULL
      AND round_id IS NOT NULL
      AND ifNull(userPrincipalName, '') != ''
      AND toDateOrNull(range_start) IS NOT NULL
      AND toDateOrNull(range_end) IS NOT NULL
      AND toDateOrNull(read_on) IS NOT NULL
),

mailbox_days AS (
    -- INVARIANT: each finished day takes the newest round that covers it, so an event
    -- deleted or moved after an older round's read no longer counts there.
    SELECT
        insight_tenant_id,
        insight_source_id,
        mailbox_id,
        date,
        max(round_id) AS newest_round_id,
        argMax(person_key, round_id) AS newest_person_key,
        argMax(email, round_id) AS newest_email
    FROM completed_reads
    ARRAY JOIN arrayMap(
        day_offset -> covered_from + day_offset,
        range(toUInt64(greatest(0, dateDiff('day', covered_from, covered_until))))
    ) AS date
    GROUP BY insight_tenant_id, insight_source_id, mailbox_id, date
),

meetings AS (
    -- INVARIANT: a meeting is an accepted invitation, or one the person organized with at
    -- least one other person invited; tentative and unanswered invitations do not count.
    SELECT
        insight_tenant_id,
        insight_source_id,
        assumeNotNull(user_id) AS mailbox_id,
        assumeNotNull(round_id) AS round_id,
        assumeNotNull(parseDateTimeBestEffortOrNull(start_time, 'UTC')) AS starts_at,
        assumeNotNull(parseDateTimeBestEffortOrNull(end_time, 'UTC')) AS ends_at
    FROM bronze_rows
    WHERE kind = 'event'
      AND user_id IS NOT NULL
      AND round_id IS NOT NULL
      AND ifNull(type, '') != 'seriesMaster'
      AND (response = 'accepted' OR (response = 'organizer' AND ifNull(other_invitees, 0) > 0))
      AND showAs = 'busy'
      AND NOT ifNull(isCancelled, false)
      AND NOT ifNull(isAllDay, false)
      AND parseDateTimeBestEffortOrNull(start_time, 'UTC') IS NOT NULL
      AND parseDateTimeBestEffortOrNull(end_time, 'UTC') IS NOT NULL
      AND dateDiff('second', parseDateTimeBestEffortOrNull(start_time, 'UTC'), parseDateTimeBestEffortOrNull(end_time, 'UTC'))
          BETWEEN 1 AND 8 * 3600
),

meeting_spans AS (
    -- A meeting across midnight is split between the UTC days it covers.
    SELECT
        insight_tenant_id,
        insight_source_id,
        mailbox_id,
        round_id,
        meeting_day AS date,
        greatest(toInt64(toUnixTimestamp(starts_at)), toInt64(toUnixTimestamp(toDateTime(meeting_day, 'UTC')))) AS span_from,
        least(toInt64(toUnixTimestamp(ends_at)), toInt64(toUnixTimestamp(toDateTime(meeting_day, 'UTC') + INTERVAL 1 DAY))) AS span_until
    FROM meetings
    ARRAY JOIN arrayMap(
        day_offset -> addDays(toDate(starts_at, 'UTC'), day_offset),
        range(toUInt64(dateDiff('day', toDate(starts_at, 'UTC'), toDate(ends_at - INTERVAL 1 SECOND, 'UTC')) + 1))
    ) AS meeting_day
),

round_days AS (
    -- INVARIANT: overlapping meetings count once, so the spans are merged in start order.
    SELECT
        insight_tenant_id,
        insight_source_id,
        mailbox_id,
        round_id,
        date,
        toInt64(count()) AS meetings,
        toInt64(arrayFold(
            (covered, span) -> (
                covered.1 + greatest(0, span.2 - greatest(span.1, covered.2)),
                greatest(covered.2, span.2)
            ),
            arraySort(groupArray((span_from, span_until))),
            (toInt64(0), toInt64(0))
        ).1) AS meeting_seconds
    FROM meeting_spans
    GROUP BY insight_tenant_id, insight_source_id, mailbox_id, round_id, date
)

SELECT
    days.insight_tenant_id AS insight_tenant_id,
    days.insight_source_id AS insight_source_id,
    -- INVARIANT: keyed by the mailbox id, which survives a change of the sign-in name.
    MD5(concat(days.insight_tenant_id, '-', ifNull(days.insight_source_id, ''), '-', days.mailbox_id, '-', toString(days.date))) AS unique_key,
    days.newest_email AS email,
    days.newest_person_key AS person_key,
    days.date AS date,
    toInt64(ifNull(found.meetings, 0)) AS meetings,
    toInt64(ifNull(found.meeting_seconds, 0)) AS meeting_seconds,
    now() AS collected_at,
    'insight_m365' AS data_source,
    toUnixTimestamp64Milli(now64()) AS _version
FROM mailbox_days AS days
LEFT JOIN round_days AS found
    ON days.insight_tenant_id = found.insight_tenant_id
   AND days.insight_source_id = found.insight_source_id
   AND days.mailbox_id = found.mailbox_id
   AND days.newest_round_id = found.round_id
   AND days.date = found.date
