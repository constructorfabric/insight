-- `day` = toDate(created_at) — Confluence timestamps are UTC.
--
-- This model emits a `_version` column (toUnixTimestamp64Milli of latest
-- extraction) so the silver RMT can deduplicate by `unique_key`. New comments
-- on an existing (page, day) bump `_version` and the silver merge picks them up.

{{ config(
    materialized='view',
    schema='staging',
    tags=['confluence', 'silver:class_wiki_engagement']
) }}

WITH comments AS (
    SELECT
        {{ bronze_tenant() }} AS insight_tenant_id, insight_source_id, page_id, comment_id, author_id,
        parseDateTime64BestEffortOrNull(coalesce(created_at, ''), 3) AS created_ts,
        resolution_status,
        0 AS is_reply,
        0 AS is_inline,
        _airbyte_extracted_at AS extracted_at
    FROM {{ source('bronze_confluence', 'wiki_footer_comments') }}
    WHERE author_id IS NOT NULL AND author_id != ''
    QUALIFY row_number() OVER (PARTITION BY unique_key ORDER BY _airbyte_extracted_at DESC) = 1

    UNION ALL

    SELECT
        {{ bronze_tenant() }} AS insight_tenant_id, insight_source_id, page_id, comment_id, author_id,
        parseDateTime64BestEffortOrNull(coalesce(created_at, ''), 3) AS created_ts,
        CAST(NULL AS Nullable(String)) AS resolution_status,
        1 AS is_reply,
        0 AS is_inline,
        _airbyte_extracted_at AS extracted_at
    FROM {{ source('bronze_confluence', 'wiki_footer_comment_replies') }}
    WHERE author_id IS NOT NULL AND author_id != ''
    QUALIFY row_number() OVER (PARTITION BY unique_key ORDER BY _airbyte_extracted_at DESC) = 1

    UNION ALL

    SELECT
        {{ bronze_tenant() }} AS insight_tenant_id, insight_source_id, page_id, comment_id, author_id,
        parseDateTime64BestEffortOrNull(coalesce(created_at, ''), 3) AS created_ts,
        resolution_status,
        0 AS is_reply,
        1 AS is_inline,
        _airbyte_extracted_at AS extracted_at
    FROM {{ source('bronze_confluence', 'wiki_inline_comments') }}
    WHERE author_id IS NOT NULL AND author_id != ''
    QUALIFY row_number() OVER (PARTITION BY unique_key ORDER BY _airbyte_extracted_at DESC) = 1

    UNION ALL

    SELECT
        {{ bronze_tenant() }} AS insight_tenant_id, insight_source_id, page_id, comment_id, author_id,
        parseDateTime64BestEffortOrNull(coalesce(created_at, ''), 3) AS created_ts,
        CAST(NULL AS Nullable(String)) AS resolution_status,
        1 AS is_reply,
        1 AS is_inline,
        _airbyte_extracted_at AS extracted_at
    FROM {{ source('bronze_confluence', 'wiki_inline_comment_replies') }}
    WHERE author_id IS NOT NULL AND author_id != ''
    QUALIFY row_number() OVER (PARTITION BY unique_key ORDER BY _airbyte_extracted_at DESC) = 1
)

SELECT
    insight_tenant_id,
    insight_source_id,
    CAST(concat(
        insight_tenant_id, '-',
        coalesce(insight_source_id, ''), '-',
        coalesce(page_id, ''), '-',
        toString(toDate(created_ts))
    ) AS String)                                            AS unique_key,
    page_id,
    toDate(created_ts)                                      AS day,
    toUInt32(count())                                       AS total_comments,
    toUInt32(countIf(is_inline = 0 AND is_reply = 0))       AS footer_comments,
    toUInt32(countIf(is_inline = 1 AND is_reply = 0))       AS inline_comments,
    toUInt32(countIf(is_reply = 1))                         AS replies,
    toUInt32(uniqExact(author_id))                          AS unique_commenters,
    toUInt32(countIf(is_inline = 1 AND is_reply = 0 AND resolution_status = 'open'))
                                                            AS unresolved_inline_count,
    'confluence'                                            AS source,
    'insight_confluence'                                    AS data_source,
    CAST(max(extracted_at) AS Nullable(DateTime64(3)))      AS collected_at,
    toUnixTimestamp64Milli(max(extracted_at))               AS _version
FROM comments
WHERE created_ts IS NOT NULL
  AND page_id IS NOT NULL AND page_id != ''
GROUP BY insight_tenant_id, insight_source_id, page_id, toDate(created_ts)
