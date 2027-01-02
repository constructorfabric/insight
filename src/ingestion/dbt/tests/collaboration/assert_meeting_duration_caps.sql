{{ config(
    tags=['data_quality'],
    severity='warn',
    store_failures=true,
    meta={
        'title': 'Meeting video/screen-share duration capped by audio',
        'domain': 'collab',
        'category': 'physical_bound',
        'tier': 'warn',
        'remediation': 'video_duration_seconds or screen_share_duration_seconds exceeds audio_duration_seconds for a person-day, which is physically impossible (audio is the full time in the meeting). Indicates a feeder stitching bug or a regression in per-participant duration wiring.'
    }
) }}
-- Sanity guard: per-user-day, neither video nor screen-share duration
-- should ever exceed audio duration (which for both feeders represents the
-- maximum time the participant was in the meeting).
--
--   • insight_m365 — both video and screen-share are exact minute-of-X and
--     are by construction ≤ audio_duration (Microsoft Graph guarantees this).
--   • insight_zoom — video / screen-share = session length × per-participant
--     flag. Audio = session length unconditionally. So Zoom rows should
--     have video / screen-share ≤ audio for any participant who joined a
--     single session that day. A row where video > audio implies either a
--     stitching bug or a regression of the per-participant flag wiring.

SELECT
    data_source,
    insight_tenant_id,
    person_key,
    date,
    audio_duration_seconds,
    video_duration_seconds,
    screen_share_duration_seconds
FROM silver.class_collab_meeting_activity FINAL
WHERE coalesce(video_duration_seconds, 0)        > coalesce(audio_duration_seconds, 0)
   OR coalesce(screen_share_duration_seconds, 0) > coalesce(audio_duration_seconds, 0)
