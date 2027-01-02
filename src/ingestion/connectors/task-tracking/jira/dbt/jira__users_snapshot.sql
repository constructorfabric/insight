{# `staging` tag: the prod jira pipeline materializes staging
   feeders only in its staging step (`tag:staging,tag:jira`) and builds silver
   with `tag:silver,tag:jira+`. `schema='staging'` is the target DATABASE, not a
   dbt tag, so it does not participate in tag selection. #}
{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='staging',
    tags=['jira', 'staging']
) }}

{{ snapshot(
    source_ref=source('bronze_jira', 'jira_user'),
    unique_key_col='unique_key',
    check_cols=[
        'display_name', 'email', 'active', 'account_type'
    ]
) }}
