{{ config(
    materialized='table',
    engine=insight_engine('ReplacingMergeTree'),
    order_by=['unique_key'],
    settings={'allow_nullable_key': 1},
    schema='staging',
    tags=['gitlab']
) }}

WITH accounts AS (
    SELECT insight_tenant_id, insight_source_id, account_id
    FROM {{ ref('gitlab__account_emails') }}

    UNION DISTINCT

    SELECT insight_tenant_id, insight_source_id, account_id
    FROM {{ ref('gitlab__account_names') }}
),

directory AS (
    SELECT
        {{ bronze_tenant() }} AS insight_tenant_id,
        insight_source_id,
        toString(id) AS account_id,
        if(coalesce(bot, false), 'bot', coalesce(state, '')) AS status
    FROM {{ source('bronze_gitlab', 'users') }} FINAL
    WHERE coalesce(id, 0) > 0
)

SELECT
    concat(a.insight_tenant_id, ':', a.insight_source_id, ':', a.account_id) AS unique_key,
    a.insight_tenant_id AS insight_tenant_id,
    a.insight_source_id AS insight_source_id,
    a.account_id AS account_id,
    coalesce(nullIf(d.status, ''), 'active') AS status
FROM accounts AS a
LEFT JOIN directory AS d
    ON  d.insight_tenant_id = a.insight_tenant_id
    AND d.insight_source_id = a.insight_source_id
    AND d.account_id        = a.account_id
