{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='staging',
    tags=['github-directory']
) }}

{{ snapshot(
    source_ref=source('bronze_github_directory', 'org_members'),
    unique_key_col='unique_key',
    check_cols=[
        'login', 'name', 'email'
    ]
) }}
