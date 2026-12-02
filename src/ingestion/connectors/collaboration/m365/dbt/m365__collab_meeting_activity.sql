{{ config(
    materialized='incremental',
    unique_key='unique_key',
    incremental_strategy='delete+insert',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    settings={'allow_nullable_key': 1},
    schema='staging',
    tags=['m365', 'silver:class_collab_meeting_activity']
) }}

WITH newest_extract AS (

    SELECT
        {{ bronze_tenant() }} AS insight_tenant_id,
        insight_source_id,
        MD5(concat(insight_tenant_id, '-', insight_source_id, '-', lower(coalesce(userPrincipalName, '')), '-', toString(reportRefreshDate))) AS unique_key,
        lower(userPrincipalName) AS user_id,
        lower(userPrincipalName) AS user_name,
        lower(userPrincipalName) AS email,
        if(userPrincipalName IS NOT NULL AND userPrincipalName != '',
           lower(userPrincipalName),
           '') AS person_key,
        toDate(reportRefreshDate) AS date,
        -- Cast counts and durations to Int64 to match zoom__collab_meeting_activity
        -- when both feeders UNION ALL into silver.class_collab_meeting_activity.
        -- Bronze stores them as Decimal(38, 9) / Float64; CH 25.3 refuses
        -- Int64 ∪ Decimal/Float with NO_COMMON_TYPE.
        toNullable(toInt64(coalesce(callCount, 0))) AS calls_count,
        toNullable(toInt64(coalesce(meetingsOrganizedCount, 0))) AS meetings_organized,
        toInt64(coalesce(meetingsAttendedCount, 0)) AS meetings_attended,
        toNullable(toInt64(coalesce(adHocMeetingsOrganizedCount, 0))) AS adhoc_meetings_organized,
        toNullable(toInt64(coalesce(adHocMeetingsAttendedCount, 0))) AS adhoc_meetings_attended,
        toNullable(toInt64(COALESCE(scheduledOneTimeMeetingsOrganizedCount, 0)
            + COALESCE(scheduledRecurringMeetingsOrganizedCount, 0))) AS scheduled_meetings_organized,
        toNullable(toInt64(COALESCE(scheduledOneTimeMeetingsAttendedCount, 0)
            + COALESCE(scheduledRecurringMeetingsAttendedCount, 0))) AS scheduled_meetings_attended,
        toNullable(toInt64({{ iso8601_duration_seconds("ifNull(audioDuration, 'PT0S')") }})) AS audio_duration_seconds,
        toNullable(toInt64({{ iso8601_duration_seconds("ifNull(videoDuration, 'PT0S')") }})) AS video_duration_seconds,
        toNullable(toInt64({{ iso8601_duration_seconds("ifNull(screenShareDuration, 'PT0S')") }})) AS screen_share_duration_seconds,
        reportPeriod AS report_period,
        toDateTime(_airbyte_extracted_at) AS collected_at,
        'insight_m365' AS data_source,
        'email' AS account_source_type,
        '' AS account_source_id,
        '' AS account_id,
        -- The daily report names no meetings.
        CAST([] AS Array(String)) AS attended_meeting_keys,
        CAST([] AS Array(String)) AS external_meeting_keys,
        toUnixTimestamp64Milli(now64()) AS _version,
        coalesce(isLicensed, false) = true AS licensed
    FROM {{ source('bronze_m365', 'teams_activity') }} FINAL
    WHERE userPrincipalName IS NOT NULL
      AND userPrincipalName != ''
      AND {{ m365_day_was_reported('teams_activity') }}
    {% if is_incremental() %}
      -- INVARIANT: the window starts at the newest extract this model has already built for
      -- the source instance, so days extracted while runs failed are built on the next run.
      AND toDate(reportRefreshDate) IN (
        SELECT DISTINCT toDate(reportRefreshDate)
        FROM {{ source('bronze_m365', 'teams_activity') }}
        WHERE _airbyte_extracted_at
              > {{ instance_incremental_watermark('collected_at', ['insight_tenant_id', 'insight_source_id'], ['insight_tenant_id', 'insight_source_id'], '3 DAY') }}
      )
    {% endif %}
    -- INVARIANT: Microsoft may return one account's UPN in a different letter case
    -- on another extract; the key is case-insensitive and the newest extract wins.
    -- The license filter runs after this pick, so an older licensed variant never
    -- stands in for a newer unlicensed one.
    ORDER BY _airbyte_extracted_at DESC
    LIMIT 1 BY unique_key

)

SELECT * EXCEPT (licensed)
FROM newest_extract
-- Drop unlicensed users (guests, ex-employees, service accounts). Their Teams
-- activity inflates team-level collab counters and produces gold rows that
-- match no person. `isLicensed` = "Selected if the user
-- is licensed to use Teams" (MS Graph getTeamsUserActivityUserDetail). Only the
-- teams_activity report exposes this flag; the email/onedrive/sharepoint feeders
-- fall back to `assignedProducts`. A NULL flag is treated as unlicensed and
-- dropped too, per the #736 proposal. See #736.
WHERE licensed
