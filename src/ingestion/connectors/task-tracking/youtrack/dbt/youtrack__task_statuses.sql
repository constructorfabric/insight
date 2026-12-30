{{ config(materialized='table', engine=insight_engine('ReplacingMergeTree', '_version'), order_by=['unique_key'], settings={'allow_nullable_key': 1}, query_settings={'join_algorithm': 'hash'}, schema='staging', tags=['youtrack', 'staging', 'silver:class_task_statuses']) }}

-- The status dimension: every value of a field bound to the `status` role that
-- a bundle lists, an operator decided, or the history shows. A value only the
-- history shows (a removed state) takes its latest name from the history and
-- its `isResolved` from the latest issue snapshot that holds it.
-- YouTrack states whether a state value resolves an issue (`isResolved`), so
-- `done` is the vendor's fact, as Jira's status category is; whether an open
-- value means `new` or `in_progress` it does not state, so that is the
-- operator's config.task_value_map decision. A decision wins over the flag,
-- and an open value nobody has decided is `undefined` — never guessed.
WITH status_fields AS (
    SELECT insight_tenant_id, insight_source_id, field_id FROM (
        SELECT * FROM {{ source('config', 'task_field_roles') }} FINAL
        WHERE data_source = 'youtrack' AND valid_from <= now64(3)
        ORDER BY valid_from DESC, recorded_at DESC
        LIMIT 1 BY insight_tenant_id, insight_source_id, field_id
    ) WHERE is_deleted = 0 AND role = 'status'
), observed AS (
    SELECT v.insight_tenant_id AS insight_tenant_id, v.insight_source_id AS insight_source_id,
        v.value_id AS value_id, v.value_name AS value_name,
        JSONExtractBool(v.value, 'isResolved') AS is_resolved
    FROM {{ ref('youtrack__bundle_values') }} AS v
    INNER JOIN status_fields AS f
        ON f.insight_tenant_id = v.insight_tenant_id AND f.insight_source_id = v.insight_source_id AND f.field_id = v.field_id
    WHERE v.value_id != ''
    LIMIT 1 BY insight_tenant_id, insight_source_id, value_id
), decided AS (
    SELECT insight_tenant_id, insight_source_id, value_id, value_display, canonical_value FROM (
        SELECT * FROM {{ source('config', 'task_value_map') }} FINAL
        WHERE data_source = 'youtrack' AND valid_from <= now64(3)
        ORDER BY valid_from DESC, recorded_at DESC
        LIMIT 1 BY insight_tenant_id, insight_source_id, field_id, value_id
    )
    WHERE is_deleted = 0 AND canonical_value IN ('new', 'in_progress', 'done', 'undefined')
    LIMIT 1 BY insight_tenant_id, insight_source_id, value_id
), named AS (
    SELECT insight_tenant_id, insight_source_id, value_id, argMax(value_display, event_order) AS value_name
    FROM (
        SELECT insight_tenant_id, insight_source_id, pair.1 AS value_id, pair.2 AS value_display, event_order
        FROM {{ ref('youtrack__task_field_history') }}
        ARRAY JOIN arrayZip(value_ids, value_displays) AS pair
        WHERE delta_action = 'set'
          AND (insight_tenant_id, insight_source_id, field_id) IN (
              SELECT insight_tenant_id, insight_source_id, field_id FROM status_fields)
    )
    WHERE value_id != '' AND value_display != ''
    GROUP BY insight_tenant_id, insight_source_id, value_id
), snapshot_flags AS (
    SELECT insight_tenant_id, insight_source_id, pairs[1].1 AS value_id,
        toBool(argMax(value_is_resolved, observed_at)) AS is_resolved
    FROM {{ ref('youtrack__issue_field_snapshot') }}
    WHERE length(pairs) = 1
      AND (insight_tenant_id, insight_source_id, field_id) IN (
          SELECT insight_tenant_id, insight_source_id, field_id FROM status_fields)
    GROUP BY insight_tenant_id, insight_source_id, value_id
), status_ids AS (
    SELECT insight_tenant_id, insight_source_id, value_id FROM observed
    UNION DISTINCT
    SELECT insight_tenant_id, insight_source_id, value_id FROM decided
    UNION DISTINCT
    SELECT insight_tenant_id, insight_source_id, value_id FROM named
), statuses AS (
    SELECT s.insight_tenant_id AS insight_tenant_id, s.insight_source_id AS insight_source_id, s.value_id AS value_id,
        coalesce(nullIf(o.value_name, ''), nullIf(d.value_display, ''), nullIf(n.value_name, '')) AS value_name,
        coalesce(nullIf(d.canonical_value, ''),
            if(if(o.value_id != '', o.is_resolved, r.is_resolved), 'done', 'undefined')) AS status_category
    FROM status_ids AS s
    LEFT JOIN observed AS o
        ON o.insight_tenant_id = s.insight_tenant_id AND o.insight_source_id = s.insight_source_id AND o.value_id = s.value_id
    LEFT JOIN decided AS d
        ON d.insight_tenant_id = s.insight_tenant_id AND d.insight_source_id = s.insight_source_id AND d.value_id = s.value_id
    LEFT JOIN named AS n
        ON n.insight_tenant_id = s.insight_tenant_id AND n.insight_source_id = s.insight_source_id AND n.value_id = s.value_id
    LEFT JOIN snapshot_flags AS r
        ON r.insight_tenant_id = s.insight_tenant_id AND r.insight_source_id = s.insight_source_id AND r.value_id = s.value_id
)
SELECT CAST(concat(ifNull(insight_tenant_id, ''), '-', insight_source_id, '-youtrack-status-', value_id) AS Nullable(String))
        AS unique_key,
    ifNull(insight_tenant_id, '') AS insight_tenant_id,
    CAST(insight_source_id AS Nullable(String)) AS insight_source_id, 'youtrack' AS data_source,
    CAST(value_id AS Nullable(String)) AS status_id, CAST(value_name AS Nullable(String)) AS status_name,
    CAST(NULL AS Nullable(Int32)) AS category_id, CAST(NULL AS Nullable(String)) AS category_key,
    CAST(status_category AS String) AS status_category, now64(3) AS collected_at,
    toUnixTimestamp64Milli(now64(3)) AS _version
FROM statuses
WHERE value_id != ''
