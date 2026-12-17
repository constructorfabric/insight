{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='staging',
    tags=['gitlab']
) }}

{{ snapshot(
    source_ref=ref('gitlab__accounts_latest'),
    unique_key_col='unique_key',
    check_cols=['status']
) }}
