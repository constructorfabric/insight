{{ config(materialized='table', schema='staging', tags=['youtrack', 'staging', 'silver:class_task_links'], engine=insight_engine('ReplacingMergeTree', '_version'), order_by=['unique_key'], settings={'allow_nullable_key': 1},
    query_settings=instance_query_settings({
        'max_bytes_before_external_group_by': 300000000,
        'max_bytes_before_external_sort': 300000000,
    })) }}

WITH observations AS (
    SELECT insight_tenant_id, insight_source_id, issue_id, id_readable, observed_at,
        arrayFlatten(arrayMap(l -> arrayMap(t -> (
            concat(JSONExtractString(l, 'linkType', 'id'), ':', JSONExtractString(l, 'direction')),
            JSONExtractString(t, 'id'), JSONExtractString(t, 'idReadable')),
            JSONExtractArrayRaw(l, 'issues')), JSONExtractArrayRaw(payload, 'links'))) AS links
    FROM {{ ref('youtrack__issue_observations') }} FINAL
    -- WORKAROUND: YouTrack fills trimmedIssues as a preview beside the full `issues`; only a longer preview means a trimmed set.
    WHERE JSONHas(payload, 'links') AND NOT arrayExists(
        l -> length(JSONExtractArrayRaw(l, 'trimmedIssues')) > length(JSONExtractArrayRaw(l, 'issues')),
        JSONExtractArrayRaw(payload, 'links'))
), timelines AS (
    SELECT insight_tenant_id, insight_source_id, issue_id,
        argMax(id_readable, observed_at) AS id_readable,
        arraySort(x -> x.1, groupArray((observed_at, links))) AS versions
    FROM observations GROUP BY insight_tenant_id, insight_source_id, issue_id
), occurrences AS (
    SELECT insight_tenant_id, insight_source_id, issue_id, id_readable, collected_at,
        version_index, version.1 AS observed_at, next_observed_at, link, link_position
    FROM (SELECT *, versions[-1].1 AS collected_at FROM timelines)
    ARRAY JOIN versions AS version, arrayEnumerate(versions) AS version_index,
        arrayPushBack(arrayPopFront(arrayMap(v -> toNullable(v.1), versions)), NULL) AS next_observed_at
    ARRAY JOIN version.2 AS link, arrayEnumerate(version.2) AS link_position
), edges AS (
    SELECT insight_tenant_id, insight_source_id, issue_id, link.1 AS link_type, link.2 AS target_id,
        any(id_readable) AS id_readable, any(collected_at) AS collected_at,
        argMax(link.3, (version_index, link_position)) AS target_readable,
        arraySort(groupUniqArray((version_index, observed_at, next_observed_at))) AS seen
    FROM occurrences GROUP BY insight_tenant_id, insight_source_id, issue_id, link_type, target_id
), spans AS (
    SELECT *, valid_from, valid_to
    FROM (SELECT *, arrayDifference(arrayMap(x -> x.1, seen)) AS steps FROM edges)
    ARRAY JOIN
        arrayFilter((x, step) -> step != 1, seen, steps).2 AS valid_from,
        arrayFilter((x, step) -> step != 1, seen, arrayPushBack(arrayPopFront(steps), 0)).3 AS valid_to
)
SELECT assumeNotNull(concat(ifNull(insight_tenant_id, ''), '-', insight_source_id, '-youtrack-', issue_id, '-', link_type, '-',
                            target_id, '-', toString(valid_from))) AS unique_key,
    ifNull(insight_tenant_id, '') AS insight_tenant_id, insight_source_id, 'youtrack' AS data_source, id_readable,
    link_type, CAST('issue' AS Enum8('issue' = 1, 'pull_request' = 2)) AS target_type,
    target_readable,
    CAST(splitByChar('-', id_readable)[1] != splitByChar('-', target_readable)[1] AS Bool) AS is_cross_repository,
    valid_from, toUInt8(0) AS valid_from_known, valid_to,
    CAST(NULL AS Nullable(String)) AS added_by, CAST(NULL AS Nullable(String)) AS removed_by,
    CAST('observation' AS Enum8('event' = 1, 'observation' = 2)) AS evidence,
    CAST(NULL AS Nullable(String)) AS origin_event_id,
    collected_at, toUInt64(toUnixTimestamp64Milli(now64(3))) AS _version,
    CAST(issue_id AS Nullable(String)) AS issue_id,
    CAST(target_id AS Nullable(String)) AS target_id
-- INVARIANT: no lambda here may capture versions or seen, and no row past timelines may carry an array of all
-- versions; a captured array is copied per element.
FROM spans
