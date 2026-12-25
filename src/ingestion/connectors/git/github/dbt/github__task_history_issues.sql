{{ config(
    materialized='table',
    engine=insight_engine('ReplacingMergeTree'),
    order_by=['unique_key'],
    schema='staging',
    tags=['github']
) }}

-- The issue columns that `github__task_field_history` reads, one row per bronze
-- issue row.
-- INVARIANT: a table, not a CTE or an ephemeral model. ClickHouse inlines a CTE
-- at each reference, and the history model reads issues at many places.
-- INVARIANT: `repo_full_name` is a key part. Bronze keeps a row per repository
-- name of an issue, and a timeline event matches its issue by that name.

WITH
issues AS (
    SELECT
        {{ bronze_tenant() }} AS insight_tenant_id,
        insight_source_id,
        toString(id)                                            AS issue_id,
        concat(repo_full_name, '#', toString(number))           AS id_readable,
        title,
        repo_full_name,
        number,
        parseDateTimeBestEffortOrNull(created_at)               AS created_at,
        author_login,
        toString(author_id)                                     AS author_id,
        COALESCE(issue_type_id, '')                             AS issue_type_id,
        COALESCE(issue_field_values_json, '[]')                 AS field_values_json,
        splitByChar(',', COALESCE(assignee_ids, ''))            AS assignee_ids,
        _airbyte_extracted_at
    FROM {{ source('bronze_github', 'issues') }} FINAL
    -- The alias is already the parsed value; an unparseable timestamp is NULL,
    -- and an issue with no creation time cannot anchor its own history.
    WHERE created_at IS NOT NULL
)

SELECT
    CAST(concat(insight_tenant_id, '-', insight_source_id, '-', issue_id, '-', repo_full_name) AS String)  AS unique_key,
    insight_tenant_id,
    insight_source_id,
    issue_id,
    id_readable,
    title,
    repo_full_name,
    number,
    created_at,
    author_login,
    author_id,
    issue_type_id,
    field_values_json,
    assignee_ids,
    _airbyte_extracted_at
FROM issues
