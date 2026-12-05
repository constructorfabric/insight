-- depends_on: {{ ref('zoom__meeting_sessions') }}
{{ config(
    materialized='incremental',
    unique_key='unique_key',
    incremental_strategy='delete+insert',
    schema='staging',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by='(unique_key)',
    settings={'allow_nullable_key': 1},
    tags=['zoom', 'silver:class_collab_meeting_activity']
) }}

-- Zoom meeting activity aggregated per user per day.
--
-- Grain: (tenant, source, person_key, date). Zoom reports an email only for a
-- participant who joined signed in; a joiner without one carries nothing but the
-- display name. Such a row is attributed through the account's user list when
-- exactly one Zoom user carries that display name (a shared name attributes
-- nobody rather than the wrong person). A name no Zoom user carries is kept as a
-- `zoom-guest` ACCOUNT: person_key `zoom-guest:<name>`, no email, and the
-- account triple (account_source_type / account_source_id / account_id; an
-- email-keyed row says 'email' and carries no account) that
-- the analytics runtime resolves through `identity.account_assignment` once an
-- operator binds the name to a person. Until then the row resolves to nobody.
-- If Zoom ever starts exposing a stable participant_id/user_id, switch to that.
--
-- Meeting-session stitching (issue #258): the (tenant, source, uuid) →
-- logical_meeting_id mapping is computed in the upstream
-- `zoom__meeting_sessions` model (per CR on PR #284/#479, so this model
-- can stay `materialized='incremental'` per DESIGN.md §3.7). We join FINAL
-- to get the latest cluster assignment per uuid; `meetings_attended` then
-- counts distinct logical meetings instead of distinct sessions,
-- collapsing host-drop rejoins. See the header of zoom__meeting_sessions
-- for threshold rationale and NULL-end_ts handling.
--
-- Duration semantics (issue #263 — tradeoff):
--
-- M365's getTeamsUserActivityUserDetail report exposes true minute-of-video
-- and minute-of-screenshare per user per day. Zoom does NOT — no Dashboard /
-- Reports endpoint we can call here returns per-participant video duration.
-- The participant payload we have in bronze carries only "did this user use
-- video / share at all during the session" signals:
--
--   p.camera             Nullable(String)  -- camera device name. NULL/'' when
--                                             no camera was used (mic-only join).
--                                             Caveat: `p.video_connection_type`
--                                             is the network transport (Reliable
--                                             UDP / P2P / TCP / ...) and is set
--                                             for audio-only joins too — it is
--                                             NOT a camera-on flag.
--   p.share_desktop      Nullable(Bool)
--   p.share_application  Nullable(Bool)
--   p.share_whiteboard   Nullable(Bool)
--
-- We use those signals to gate the session's company time, so a participant who
-- never turned on the camera contributes video_duration_seconds=0
-- (matching the Teams semantics directionally). We deliberately DO NOT
-- use the `has_video` / `has_screen_share` flags carried through
-- `zoom__meeting_sessions` — those are MEETING-level (any participant
-- ever turned on video) and would count the full session for every
-- attendee of a meeting where someone else had video.
--
-- Known limitation that this fix does NOT eliminate: if a Zoom
-- participant turned the camera on for one minute and then off for the
-- remaining 59, their `camera` device name is still populated for the
-- session and all of that session's company time is attributed to
-- `video_duration_seconds`. Zoom rows therefore still OVER-ESTIMATE
-- video / screen-share duration vs the true minute-of-X numbers M365
-- produces. Cross-vendor aggregates that sum `video_duration_seconds`
-- across Zoom and M365 are NOT directly comparable.
--
-- True minute-of-video parity would require the Zoom Dashboard QoS
-- endpoint (`/metrics/meetings/{id}/participants/qos`) — paid tier,
-- separate stream, new rate-limit budget. Tracked as a follow-up to
-- #263.

{%- set participants = source('bronze_zoom', 'participants') %}
{%- set meetings = source('bronze_zoom', 'meetings') %}
{%- set joined_meetings = source('bronze_zoom', 'joined_meetings') %}
{%- set joined_at = "parseDateTimeOrNull(join_time, '%m/%d/%Y %H:%i', 'UTC')" %}
{%- set left_at = "parseDateTimeOrNull(leave_time, '%m/%d/%Y %H:%i', 'UTC')" %}
WITH
{%- if is_incremental() %}
-- INVARIANT: the watermark is the source EXTRACT time, not the meeting date, because
-- re-pulled rows carry a fresh `_airbyte_extracted_at`. It starts at the newest extract
-- this model has already built for the source instance, so meetings extracted while runs
-- failed are built on the next run. Company time depends on every attendee, so a
-- late attendee re-opens all dates of that meeting.
recently_extracted_meetings AS (
    SELECT DISTINCT meeting_uuid
    FROM {{ participants }}
    WHERE _airbyte_extracted_at
          > {{ instance_incremental_watermark('collected_at', ['insight_tenant_id', 'insight_source_id'], ['insight_tenant_id', 'insight_source_id'], '3 DAY') }}
    UNION DISTINCT
    SELECT DISTINCT uuid AS meeting_uuid
    FROM {{ meetings }}
    WHERE _airbyte_extracted_at
          > {{ instance_incremental_watermark('collected_at', ['insight_tenant_id', 'insight_source_id'], ['insight_tenant_id', 'insight_source_id'], '3 DAY') }}
),

dates_to_rebuild AS (
    SELECT DISTINCT toDate(parseDateTimeBestEffortOrNull(join_time), 'UTC') AS date
    FROM {{ participants }}
    WHERE meeting_uuid IN (SELECT meeting_uuid FROM recently_extracted_meetings)
    UNION DISTINCT
    SELECT DISTINCT toDate(parseDateTimeBestEffortOrNull(start_time), 'UTC') AS date
    FROM {{ meetings }}
    WHERE uuid IN (SELECT meeting_uuid FROM recently_extracted_meetings)
    UNION DISTINCT
    SELECT DISTINCT toDate({{ joined_at }}, 'UTC') AS date
    FROM {{ joined_meetings }}
    WHERE _airbyte_extracted_at
          > {{ instance_incremental_watermark('collected_at', ['insight_tenant_id', 'insight_source_id'], ['insight_tenant_id', 'insight_source_id'], '3 DAY') }}
      AND {{ joined_at }} IS NOT NULL
),

meetings_in_scope AS (
    SELECT DISTINCT meeting_uuid
    FROM {{ participants }}
    WHERE toDate(parseDateTimeBestEffortOrNull(join_time), 'UTC') IN (SELECT date FROM dates_to_rebuild)
    UNION DISTINCT
    SELECT DISTINCT uuid AS meeting_uuid
    FROM {{ meetings }}
    WHERE toDate(parseDateTimeBestEffortOrNull(start_time), 'UTC') IN (SELECT date FROM dates_to_rebuild)
),
{%- endif %}

zoom_user_emails AS (
    -- INVARIANT: a display name stands in for an email only when exactly one Zoom
    -- user of the account carries it; a shared name resolves to nobody.
    SELECT
        insight_tenant_id,
        insight_source_id,
        name_key,
        -- WORKAROUND: the output must not reuse the inner column's name, or the
        -- HAVING below resolves the alias and ClickHouse rejects the nested aggregate.
        any(email) AS user_email
    FROM (
        SELECT
            {{ bronze_tenant() }} AS insight_tenant_id,
            insight_source_id,
            lowerUTF8(trim(display_name)) AS name_key,
            lower(email) AS email
        FROM {{ source('bronze_zoom', 'users') }}
        WHERE email IS NOT NULL AND email != ''
          AND display_name IS NOT NULL AND trim(display_name) != ''
        ORDER BY _airbyte_extracted_at DESC
        LIMIT 1 BY insight_tenant_id, insight_source_id, id
    )
    GROUP BY insight_tenant_id, insight_source_id, name_key
    HAVING uniqExact(email) = 1
),

deduped_participants AS (
    SELECT
        p.insight_tenant_id AS insight_tenant_id,
        p.insight_source_id AS insight_source_id,
        p.meeting_uuid AS meeting_uuid,
        p.participant_uuid AS participant_uuid,
        if(p.email IS NOT NULL AND p.email != '', p.email, nullIf(u.user_email, '')) AS email,
        p.name_key AS name_key,
        -- INVARIANT: an attendee is one person however many devices joined: the
        -- email when known, else the display name as a guest account.
        if(email IS NOT NULL AND email != '', lower(email), concat('zoom-guest:', p.name_key)) AS person_key,
        p.user_name AS user_name,
        p.camera AS camera,
        p.share_desktop AS share_desktop,
        p.share_application AS share_application,
        p.share_whiteboard AS share_whiteboard,
        p.joined_at AS joined_at,
        p.left_at AS left_at,
        p.extracted_at AS extracted_at
    FROM (
        SELECT
            {{ bronze_tenant() }} AS insight_tenant_id,
            insight_source_id,
            meeting_uuid,
            participant_uuid,
            email,
            user_name,
            lowerUTF8(trim(coalesce(user_name, ''))) AS name_key,
            camera,
            share_desktop,
            share_application,
            share_whiteboard,
            parseDateTimeBestEffortOrNull(join_time) AS joined_at,
            parseDateTimeBestEffortOrNull(leave_time) AS left_at,
            _airbyte_extracted_at AS extracted_at
        FROM {{ participants }}
        WHERE parseDateTimeBestEffortOrNull(join_time) IS NOT NULL
          -- INVARIANT: time spent waiting to be admitted is not time in the meeting.
          AND coalesce(status, '') != 'in_waiting_room'
        {%- if is_incremental() %}
          AND meeting_uuid IN (SELECT meeting_uuid FROM meetings_in_scope)
        {%- endif %}
        -- WORKAROUND: Airbyte re-emits identical participant rows; keep the latest one.
        ORDER BY _airbyte_extracted_at DESC
        LIMIT 1 BY insight_tenant_id, insight_source_id, meeting_uuid, participant_uuid, joined_at
    ) AS p
    LEFT JOIN zoom_user_emails AS u
        ON u.insight_tenant_id = p.insight_tenant_id
        AND u.insight_source_id = p.insight_source_id
        AND u.name_key = p.name_key
),

attendee_sessions AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        meeting_uuid,
        if(
            name_key != '' OR (email IS NOT NULL AND email != ''),
            person_key,
            concat('guest:', ifNull(participant_uuid, ''))
        ) AS attendee,
        joined_at,
        left_at
    FROM deduped_participants
),

attendance AS (
    SELECT DISTINCT
        insight_tenant_id,
        insight_source_id,
        meeting_uuid,
        attendee
    FROM attendee_sessions
),

attendee_presence AS (
    -- INVARIANT: an attendee's own overlapping sessions merge into one presence, so
    -- presence counts people, not devices.
    SELECT
        insight_tenant_id,
        insight_source_id,
        meeting_uuid,
        sipHash64(attendee) AS attendee_hash,
        arrayFold(
            (merged, span) -> if(
                length(merged) > 0 AND span.1 <= merged[-1].2,
                arrayPushBack(arrayPopBack(merged), (merged[-1].1, greatest(merged[-1].2, span.2))),
                arrayPushBack(merged, span)
            ),
            arraySort(groupArray((
                toInt64(toUnixTimestamp(assumeNotNull(joined_at))),
                toInt64(toUnixTimestamp(assumeNotNull(left_at)))
            ))),
            CAST([], 'Array(Tuple(Int64, Int64))')
        ) AS presence_spans
    FROM attendee_sessions
    WHERE left_at IS NOT NULL AND left_at > joined_at
    GROUP BY insight_tenant_id, insight_source_id, meeting_uuid, attendee
),

presence_changes AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        meeting_uuid,
        change.1 AS changed_at,
        change.2 AS present_delta,
        attendee_hash
    FROM attendee_presence
    ARRAY JOIN arrayFlatten(arrayMap(
        span -> [(span.1, toInt64(1)), (span.2, toInt64(-1))],
        presence_spans
    )) AS change
),

presence_steps AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        meeting_uuid,
        changed_at,
        sum(present_delta) AS present_delta,
        groupBitXor(attendee_hash) AS attendee_toggle
    FROM presence_changes
    GROUP BY insight_tenant_id, insight_source_id, meeting_uuid, changed_at
),

presence_segments AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        meeting_uuid,
        changed_at AS segment_from,
        leadInFrame(changed_at) OVER meeting_timeline AS segment_until,
        sum(present_delta) OVER meeting_so_far AS present,
        groupBitXor(attendee_toggle) OVER meeting_so_far AS present_hashes
    FROM presence_steps
    WINDOW
        meeting_timeline AS (
            PARTITION BY insight_tenant_id, insight_source_id, meeting_uuid
            ORDER BY changed_at
            ROWS BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING
        ),
        meeting_so_far AS (
            PARTITION BY insight_tenant_id, insight_source_id, meeting_uuid
            ORDER BY changed_at
            ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW
        )
),

solo_segments AS (
    -- INVARIANT: with exactly one person present, the XOR of present hashes is that
    -- person's hash, because each presence span toggles its hash in and out once.
    SELECT
        insight_tenant_id,
        insight_source_id,
        meeting_uuid,
        present_hashes AS attendee_hash,
        segment_from,
        segment_until
    FROM presence_segments
    WHERE present = 1 AND segment_until > segment_from
),

sessions_with_company AS (
    -- INVARIANT: company time is the session minus the stretches where its attendee was
    -- the only person present, so a pause with nobody else adds nothing.
    SELECT
        own.insight_tenant_id AS insight_tenant_id,
        own.insight_source_id AS insight_source_id,
        own.meeting_uuid AS meeting_uuid,
        own.email AS email,
        own.person_key AS person_key,
        own.name_key AS name_key,
        own.user_name AS user_name,
        own.camera AS camera,
        own.share_desktop AS share_desktop,
        own.share_application AS share_application,
        own.share_whiteboard AS share_whiteboard,
        own.joined_at AS joined_at,
        max(own.extracted_at) AS extracted_at,
        greatest(0, ifNull(dateDiff('second', own.joined_at, own.left_at), 0)) AS session_seconds,
        -- WORKAROUND: an unmatched LEFT JOIN gives NULL or 0 depending on join_use_nulls,
        -- and greatest()/least() skip NULL, so test for a match before clipping.
        toInt64(greatest(0, session_seconds - sum(if(
            ifNull(solo.segment_until, 0) = 0,
            0,
            greatest(0,
                least(toInt64(toUnixTimestamp(own.left_at)), solo.segment_until)
                - greatest(toInt64(toUnixTimestamp(own.joined_at)), solo.segment_from)
            )
        )))) AS company_seconds
    FROM deduped_participants AS own
    LEFT JOIN solo_segments AS solo
        ON solo.insight_tenant_id = own.insight_tenant_id
        AND solo.insight_source_id = own.insight_source_id
        AND solo.meeting_uuid = own.meeting_uuid
        AND solo.attendee_hash = sipHash64(own.person_key)
    -- A row with neither an email nor a display name is nobody's.
    WHERE (own.email IS NOT NULL AND own.email != '') OR own.name_key != ''
    GROUP BY
        own.insight_tenant_id,
        own.insight_source_id,
        own.meeting_uuid,
        own.participant_uuid,
        own.email,
        own.person_key,
        own.name_key,
        own.user_name,
        own.camera,
        own.share_desktop,
        own.share_application,
        own.share_whiteboard,
        own.joined_at,
        own.left_at
),

attended_days AS (
    SELECT
        p.insight_tenant_id AS insight_tenant_id,
        p.insight_source_id AS insight_source_id,
        p.person_key AS person_key,
        toDate(p.joined_at, 'UTC') AS date,
        min(p.email) AS attendee_email,
        coalesce(max(p.user_name), '') AS attendee_name,
        -- INVARIANT: 'email' says the row is keyed by person_key and carries no
        -- account; gold emits the account triple only for the other values.
        if(min(p.email) IS NULL, 'zoom-guest', 'email') AS account_source_type,
        if(min(p.email) IS NULL, coalesce(p.insight_source_id, ''), '') AS account_source_id,
        if(min(p.email) IS NULL, any(p.name_key), '') AS account_id,
        -- INVARIANT: logical_meeting_id folds host-drop rejoins into one meeting;
        -- meeting_uuid stands in until the meeting is stitched.
        toInt64(uniqExactIf(coalesce(ml.logical_meeting_id, p.meeting_uuid), p.company_seconds > 0)) AS meetings_attended,
        -- INVARIANT: the same meetings meetings_attended counts; gold counts each
        -- once for a person however many addresses joined it.
        arraySort(groupUniqArrayIf(coalesce(ml.logical_meeting_id, p.meeting_uuid), p.company_seconds > 0)) AS attended_meeting_keys,
        toInt64(sum(p.company_seconds)) AS audio_duration_seconds,
        -- INVARIANT: video is gated by the participant's own camera, not the meeting-level
        -- has_video flag, which would credit everyone in a meeting where anyone had video.
        toInt64(sumIf(p.company_seconds, p.camera IS NOT NULL AND p.camera != '')) AS video_duration_seconds,
        toInt64(sumIf(
            p.company_seconds,
            coalesce(p.share_desktop, false)
            OR coalesce(p.share_application, false)
            OR coalesce(p.share_whiteboard, false)
        )) AS screen_share_duration_seconds,
        max(p.extracted_at) AS extracted_at
    FROM sessions_with_company AS p
    LEFT JOIN {{ ref('zoom__meeting_sessions') }} AS ml FINAL
        ON p.meeting_uuid = ml.uuid
        AND p.insight_tenant_id = ml.insight_tenant_id
        AND p.insight_source_id = ml.insight_source_id
    GROUP BY insight_tenant_id, insight_source_id, person_key, date
),

external_sessions AS (
    -- INVARIANT: a meeting in bronze_zoom.meetings is internal.
    SELECT
        {{ bronze_tenant() }} AS insight_tenant_id,
        insight_source_id,
        uuid AS meeting_uuid,
        lower(user_email) AS person_key,
        user_email,
        {{ joined_at }} AS joined_at,
        {{ left_at }} AS left_at,
        _airbyte_extracted_at AS extracted_at
    FROM {{ joined_meetings }}
    WHERE uuid IS NOT NULL AND uuid != ''
      AND user_email IS NOT NULL AND user_email != ''
      AND {{ joined_at }} IS NOT NULL
      AND {{ left_at }} > {{ joined_at }}
      AND (insight_tenant_id, insight_source_id, uuid) NOT IN (
          SELECT {{ bronze_tenant() }}, insight_source_id, uuid
          FROM {{ meetings }}
          WHERE uuid IS NOT NULL
      )
    {%- if is_incremental() %}
      AND toDate({{ joined_at }}, 'UTC') IN (SELECT date FROM dates_to_rebuild)
    {%- endif %}
    -- WORKAROUND: each sync reads the report again; keep the latest row.
    ORDER BY _airbyte_extracted_at DESC
    LIMIT 1 BY insight_tenant_id, insight_source_id, meeting_uuid, person_key, joined_at
),

external_presence AS (
    -- INVARIANT: overlapping sessions of one person count once.
    SELECT
        insight_tenant_id,
        insight_source_id,
        meeting_uuid,
        person_key,
        min(user_email) AS user_email,
        toDate(min(joined_at), 'UTC') AS date,
        arrayFold(
            (merged, span) -> if(
                length(merged) > 0 AND span.1 <= merged[-1].2,
                arrayPushBack(arrayPopBack(merged), (merged[-1].1, greatest(merged[-1].2, span.2))),
                arrayPushBack(merged, span)
            ),
            arraySort(groupArray((
                toInt64(toUnixTimestamp(assumeNotNull(joined_at))),
                toInt64(toUnixTimestamp(assumeNotNull(left_at)))
            ))),
            CAST([], 'Array(Tuple(Int64, Int64))')
        ) AS presence_spans,
        max(extracted_at) AS extracted_at
    FROM external_sessions
    GROUP BY insight_tenant_id, insight_source_id, meeting_uuid, person_key
),

external_days AS (
    -- INVARIANT: Zoom reports only meetings with 2+ participants, so all time counts.
    SELECT
        insight_tenant_id,
        insight_source_id,
        person_key,
        date,
        min(user_email) AS attendee_email,
        toInt64(uniqExact(meeting_uuid)) AS meetings_attended,
        arraySort(groupUniqArray(meeting_uuid)) AS external_meeting_keys,
        toInt64(sum(arraySum(span -> span.2 - span.1, presence_spans))) AS audio_duration_seconds,
        max(extracted_at) AS extracted_at
    FROM external_presence
    GROUP BY insight_tenant_id, insight_source_id, person_key, date
),

hosted_sessions AS (
    SELECT
        {{ bronze_tenant() }} AS insight_tenant_id,
        insight_source_id,
        uuid AS meeting_uuid,
        email AS host_email,
        parseDateTimeBestEffortOrNull(start_time) AS started_at,
        _airbyte_extracted_at AS extracted_at
    FROM {{ meetings }}
    WHERE email IS NOT NULL AND email != ''
      AND uuid IS NOT NULL AND uuid != ''
      AND parseDateTimeBestEffortOrNull(start_time) IS NOT NULL
    {%- if is_incremental() %}
      AND uuid IN (SELECT meeting_uuid FROM meetings_in_scope)
    {%- endif %}
    ORDER BY _airbyte_extracted_at DESC
    LIMIT 1 BY insight_tenant_id, insight_source_id, uuid
),

attended_by_others AS (
    SELECT
        h.insight_tenant_id AS insight_tenant_id,
        h.insight_source_id AS insight_source_id,
        h.meeting_uuid AS meeting_uuid,
        h.host_email AS host_email,
        h.started_at AS started_at,
        max(h.extracted_at) AS extracted_at
    FROM hosted_sessions AS h
    INNER JOIN attendance AS a
        ON a.insight_tenant_id = h.insight_tenant_id
        AND a.insight_source_id = h.insight_source_id
        AND a.meeting_uuid = h.meeting_uuid
        AND a.attendee != lower(h.host_email)
    GROUP BY insight_tenant_id, insight_source_id, meeting_uuid, host_email, started_at
),

organized_days AS (
    -- INVARIANT: like attendance, a stitched meeting counts once per UTC day it ran,
    -- so organized and attended meetings stay comparable day by day.
    SELECT
        o.insight_tenant_id AS insight_tenant_id,
        o.insight_source_id AS insight_source_id,
        lower(o.host_email) AS person_key,
        toDate(o.started_at, 'UTC') AS date,
        min(o.host_email) AS organizer_email,
        toInt64(uniqExact(coalesce(ml.logical_meeting_id, o.meeting_uuid))) AS meetings_organized,
        max(o.extracted_at) AS extracted_at
    FROM attended_by_others AS o
    LEFT JOIN {{ ref('zoom__meeting_sessions') }} AS ml FINAL
        ON o.meeting_uuid = ml.uuid
        AND o.insight_tenant_id = ml.insight_tenant_id
        AND o.insight_source_id = ml.insight_source_id
    GROUP BY insight_tenant_id, insight_source_id, person_key, date
),

person_days AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        person_key,
        date,
        attendee_email                AS contact_email,
        attendee_name                 AS display_name,
        account_source_type,
        account_source_id,
        account_id,
        toUInt8(1)                    AS from_attendance,
        meetings_attended,
        attended_meeting_keys,
        CAST([] AS Array(String))     AS external_meeting_keys,
        audio_duration_seconds,
        video_duration_seconds,
        screen_share_duration_seconds,
        toInt64(0)                    AS meetings_organized,
        extracted_at
    FROM attended_days
    UNION ALL
    SELECT
        insight_tenant_id,
        insight_source_id,
        person_key,
        date,
        attendee_email                AS contact_email,
        ''                            AS display_name,
        'email'                       AS account_source_type,
        ''                            AS account_source_id,
        ''                            AS account_id,
        toUInt8(1)                    AS from_attendance,
        meetings_attended,
        external_meeting_keys         AS attended_meeting_keys,
        external_meeting_keys,
        audio_duration_seconds,
        toInt64(0)                    AS video_duration_seconds,
        toInt64(0)                    AS screen_share_duration_seconds,
        toInt64(0)                    AS meetings_organized,
        extracted_at
    FROM external_days
    UNION ALL
    SELECT
        insight_tenant_id,
        insight_source_id,
        person_key,
        date,
        organizer_email               AS contact_email,
        ''                            AS display_name,
        'email'                       AS account_source_type,
        ''                            AS account_source_id,
        ''                            AS account_id,
        toUInt8(0)                    AS from_attendance,
        toInt64(0)                    AS meetings_attended,
        CAST([] AS Array(String))     AS attended_meeting_keys,
        CAST([] AS Array(String))     AS external_meeting_keys,
        toInt64(0)                    AS audio_duration_seconds,
        toInt64(0)                    AS video_duration_seconds,
        toInt64(0)                    AS screen_share_duration_seconds,
        meetings_organized,
        extracted_at
    FROM organized_days
)

SELECT
    insight_tenant_id,
    insight_source_id,
    MD5(concat(insight_tenant_id, '-', insight_source_id, '-', person_key, '-', toString(date))) AS unique_key,
    argMax(contact_email, (from_attendance, contact_email)) AS user_id,
    toNullable(max(display_name)) AS user_name,
    user_id AS email,
    person_key,
    date,
    CAST(NULL AS Nullable(Int64)) AS calls_count,
    toNullable(sum(meetings_organized)) AS meetings_organized,
    sum(meetings_attended) AS meetings_attended,
    CAST(NULL AS Nullable(Int64)) AS adhoc_meetings_organized,
    CAST(NULL AS Nullable(Int64)) AS adhoc_meetings_attended,
    CAST(NULL AS Nullable(Int64)) AS scheduled_meetings_organized,
    CAST(NULL AS Nullable(Int64)) AS scheduled_meetings_attended,
    toNullable(sum(audio_duration_seconds)) AS audio_duration_seconds,
    toNullable(sum(video_duration_seconds)) AS video_duration_seconds,
    toNullable(sum(screen_share_duration_seconds)) AS screen_share_duration_seconds,
    CAST(NULL AS Nullable(String)) AS report_period,
    toDateTime(max(extracted_at)) AS collected_at,
    'insight_zoom' AS data_source,
    any(account_source_type) AS account_source_type,
    any(account_source_id) AS account_source_id,
    any(account_id) AS account_id,
    arraySort(groupUniqArrayArray(attended_meeting_keys)) AS attended_meeting_keys,
    arraySort(groupUniqArrayArray(external_meeting_keys)) AS external_meeting_keys,
    toUnixTimestamp64Milli(now64()) AS _version
FROM person_days
{%- if is_incremental() %}
WHERE date IN (SELECT date FROM dates_to_rebuild)
{%- endif %}
GROUP BY insight_tenant_id, insight_source_id, person_key, date
