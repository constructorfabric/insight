{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='staging',
    tags=['active-directory', 'silver', 'silver:identity_inputs']
) }}

{# Emit parent_email/parent_id identity signals by resolving AD managerDn → manager
   email/id, plus two edge cases the naive managerDn-diff misses:

   1. manager_removed: managerDn changes to empty — must DELETE the previously
      emitted parent_email/parent_id rows, or the employee stays attached to a
      stale manager in org_chart forever.
   2. manager_email_changed: the MANAGER's own mail/userPrincipalName changes.
      A report's managerDn (a DN) didn't change, so the naive diff never re-emits
      parent_email for that report — it would keep pointing at the manager's old
      address. Fan the manager's new email out to every current direct report
      (current bronze `managerDn = manager's distinguishedName`).

   AD's manager is stored as a Distinguished Name (DN), not an email — e.g.
   `CN=John Doe,OU=R\&D,...,DC=corp,DC=acronis,DC=com`. The seeder's org_chart
   rebuild joins `parent_email` against `email` observations, so we resolve the DN
   to the manager's email via a self-join on `distinguishedName`.

   This mirrors how BambooHR emits `supervisorEmail` as `parent_email` and Workday
   emits `Manager_Work_Email` as `parent_email`.
#}

WITH history AS (
    SELECT *
    FROM {{ ref('active_directory__users_fields_history') }}
    {% if is_incremental() %}
    WHERE updated_at > {{ instance_incremental_watermark(
        '_synced_at',
        [tenant_uuid('insight_tenant_id'), "toUUID(UUIDNumToString(sipHash128(coalesce(insight_source_id, ''))))"],
        ['insight_tenant_id', 'insight_source_id']
    ) }}
    {% endif %}
),

-- Guarded here, not only in the output: every join below compares this tenant,
-- and a NULL one would otherwise just fail to match and drop out silently.
current_users AS (
    SELECT * REPLACE ({{ bronze_tenant() }} AS insight_tenant_id)
    FROM {{ source('bronze_active_directory', 'users') }} FINAL
),

manager_changes AS (
    SELECT
        h.insight_tenant_id,
        h.insight_source_id,
        h.entity_id,
        h.new_value AS manager_dn,
        h.updated_at,
        -- Resolve the manager DN to their primary email
        coalesce(mgr.mail, mgr.userPrincipalName) AS manager_email,
        mgr.id AS manager_source_id
    FROM history h
    LEFT JOIN current_users mgr
        ON h.new_value = mgr.distinguishedName
       AND h.insight_tenant_id = mgr.insight_tenant_id
       AND h.insight_source_id = mgr.insight_source_id
    WHERE h.field_name = 'managerDn'
      AND h.new_value != ''
),

manager_removed AS (
    SELECT
        h.insight_tenant_id,
        h.insight_source_id,
        h.entity_id,
        h.updated_at
    FROM history h
    WHERE h.field_name = 'managerDn'
      AND h.new_value = ''
),

-- A manager's own mail/UPN changed: fan the new email out to every current
-- direct report (their managerDn still points at this manager's DN).
manager_email_changes AS (
    SELECT DISTINCT
        report.insight_tenant_id AS insight_tenant_id,
        report.insight_source_id AS insight_source_id,
        report.id AS entity_id,
        h.updated_at AS updated_at,
        coalesce(mgr.mail, mgr.userPrincipalName) AS manager_email
    FROM history h
    INNER JOIN current_users mgr
        ON h.entity_id = mgr.id
       AND h.insight_tenant_id = mgr.insight_tenant_id
       AND h.insight_source_id = mgr.insight_source_id
    INNER JOIN current_users report
        ON report.managerDn = mgr.distinguishedName
       AND report.insight_tenant_id = mgr.insight_tenant_id
       AND report.insight_source_id = mgr.insight_source_id
    WHERE h.field_name IN ('mail', 'userPrincipalName')
),

-- Manager's mail AND userPrincipalName both went empty: no email signal left,
-- so DELETE the stale parent_email instead of silently keeping the old value.
manager_email_removed AS (
    SELECT DISTINCT
        report.insight_tenant_id AS insight_tenant_id,
        report.insight_source_id AS insight_source_id,
        report.id AS entity_id,
        h.updated_at AS updated_at
    FROM history h
    INNER JOIN current_users mgr
        ON h.entity_id = mgr.id
       AND h.insight_tenant_id = mgr.insight_tenant_id
       AND h.insight_source_id = mgr.insight_source_id
    INNER JOIN current_users report
        ON report.managerDn = mgr.distinguishedName
       AND report.insight_tenant_id = mgr.insight_tenant_id
       AND report.insight_source_id = mgr.insight_source_id
    WHERE h.field_name IN ('mail', 'userPrincipalName')
      AND coalesce(mgr.mail, mgr.userPrincipalName, '') = ''
)

-- parent_email: resolved manager email for org_chart building
SELECT
    CAST(concat(
        coalesce(insight_tenant_id, ''), '-',
        coalesce(r.insight_source_id, ''), '-',
        'active-directory', '-',
        coalesce(entity_id, ''), '-',
        'parent_email', '-',
        'UPSERT-',
        toString(toUnixTimestamp64Milli(toDateTime64(updated_at, 3)))
    ) AS String) AS unique_key,
    {{ tenant_uuid('insight_tenant_id') }} AS insight_tenant_id,
    toUUID(UUIDNumToString(sipHash128(coalesce(r.insight_source_id, '')))) AS insight_source_id,
    'active-directory' AS insight_source_type,
    entity_id AS source_account_id,
    'parent_email' AS value_type,
    manager_email AS value,
    'bronze_active_directory.users.managerDn' AS value_field_name,
    'UPSERT' AS operation_type,
    toDateTime64(updated_at, 3) AS _synced_at,
    toUnixTimestamp64Milli(toDateTime64(updated_at, 3)) AS _version
FROM manager_changes AS r
WHERE manager_email IS NOT NULL AND manager_email != ''

UNION ALL

-- parent_id: manager's source_person_id for direct parent_person_id resolution
SELECT
    CAST(concat(
        coalesce(insight_tenant_id, ''), '-',
        coalesce(r.insight_source_id, ''), '-',
        'active-directory', '-',
        coalesce(entity_id, ''), '-',
        'parent_id', '-',
        'UPSERT-',
        toString(toUnixTimestamp64Milli(toDateTime64(updated_at, 3)))
    ) AS String) AS unique_key,
    {{ tenant_uuid('insight_tenant_id') }} AS insight_tenant_id,
    toUUID(UUIDNumToString(sipHash128(coalesce(r.insight_source_id, '')))) AS insight_source_id,
    'active-directory' AS insight_source_type,
    entity_id AS source_account_id,
    'parent_id' AS value_type,
    manager_source_id AS value,
    'bronze_active_directory.users.managerDn' AS value_field_name,
    'UPSERT' AS operation_type,
    toDateTime64(updated_at, 3) AS _synced_at,
    toUnixTimestamp64Milli(toDateTime64(updated_at, 3)) AS _version
FROM manager_changes AS r
WHERE manager_source_id IS NOT NULL AND manager_source_id != ''

UNION ALL

-- manager removed: DELETE the stale parent_email observation
SELECT
    CAST(concat(
        coalesce(insight_tenant_id, ''), '-',
        coalesce(r.insight_source_id, ''), '-',
        'active-directory', '-',
        coalesce(entity_id, ''), '-',
        'parent_email', '-',
        'DELETE-',
        toString(toUnixTimestamp64Milli(toDateTime64(updated_at, 3)))
    ) AS String) AS unique_key,
    {{ tenant_uuid('insight_tenant_id') }} AS insight_tenant_id,
    toUUID(UUIDNumToString(sipHash128(coalesce(r.insight_source_id, '')))) AS insight_source_id,
    'active-directory' AS insight_source_type,
    entity_id AS source_account_id,
    'parent_email' AS value_type,
    '' AS value,
    'bronze_active_directory.users.managerDn' AS value_field_name,
    'DELETE' AS operation_type,
    toDateTime64(updated_at, 3) AS _synced_at,
    toUnixTimestamp64Milli(toDateTime64(updated_at, 3)) AS _version
FROM manager_removed AS r

UNION ALL

-- manager removed: DELETE the stale parent_id observation
SELECT
    CAST(concat(
        coalesce(insight_tenant_id, ''), '-',
        coalesce(r.insight_source_id, ''), '-',
        'active-directory', '-',
        coalesce(entity_id, ''), '-',
        'parent_id', '-',
        'DELETE-',
        toString(toUnixTimestamp64Milli(toDateTime64(updated_at, 3)))
    ) AS String) AS unique_key,
    {{ tenant_uuid('insight_tenant_id') }} AS insight_tenant_id,
    toUUID(UUIDNumToString(sipHash128(coalesce(r.insight_source_id, '')))) AS insight_source_id,
    'active-directory' AS insight_source_type,
    entity_id AS source_account_id,
    'parent_id' AS value_type,
    '' AS value,
    'bronze_active_directory.users.managerDn' AS value_field_name,
    'DELETE' AS operation_type,
    toDateTime64(updated_at, 3) AS _synced_at,
    toUnixTimestamp64Milli(toDateTime64(updated_at, 3)) AS _version
FROM manager_removed AS r

UNION ALL

-- manager's own email changed: re-emit parent_email for every current direct report
SELECT
    CAST(concat(
        coalesce(insight_tenant_id, ''), '-',
        coalesce(r.insight_source_id, ''), '-',
        'active-directory', '-',
        coalesce(entity_id, ''), '-',
        'parent_email', '-',
        'UPSERT-',
        toString(toUnixTimestamp64Milli(toDateTime64(updated_at, 3)))
    ) AS String) AS unique_key,
    {{ tenant_uuid('insight_tenant_id') }} AS insight_tenant_id,
    toUUID(UUIDNumToString(sipHash128(coalesce(r.insight_source_id, '')))) AS insight_source_id,
    'active-directory' AS insight_source_type,
    entity_id AS source_account_id,
    'parent_email' AS value_type,
    manager_email AS value,
    'bronze_active_directory.users.mail' AS value_field_name,
    'UPSERT' AS operation_type,
    toDateTime64(updated_at, 3) AS _synced_at,
    toUnixTimestamp64Milli(toDateTime64(updated_at, 3)) AS _version
FROM manager_email_changes AS r
WHERE manager_email IS NOT NULL AND manager_email != ''

UNION ALL

-- manager lost its last email signal: DELETE the stale parent_email for every current direct report
SELECT
    CAST(concat(
        coalesce(insight_tenant_id, ''), '-',
        coalesce(r.insight_source_id, ''), '-',
        'active-directory', '-',
        coalesce(entity_id, ''), '-',
        'parent_email', '-',
        'DELETE-',
        toString(toUnixTimestamp64Milli(toDateTime64(updated_at, 3)))
    ) AS String) AS unique_key,
    {{ tenant_uuid('insight_tenant_id') }} AS insight_tenant_id,
    toUUID(UUIDNumToString(sipHash128(coalesce(r.insight_source_id, '')))) AS insight_source_id,
    'active-directory' AS insight_source_type,
    entity_id AS source_account_id,
    'parent_email' AS value_type,
    '' AS value,
    'bronze_active_directory.users.mail' AS value_field_name,
    'DELETE' AS operation_type,
    toDateTime64(updated_at, 3) AS _synced_at,
    toUnixTimestamp64Milli(toDateTime64(updated_at, 3)) AS _version
FROM manager_email_removed AS r
