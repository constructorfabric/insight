{{ config(
    materialized='table',
    schema='staging',
    tags=['gitlab', 'silver']
) }}

{{ fields_history(
    snapshot_ref=ref('gitlab__accounts_snapshot'),
    entity_id_col='account_id',
    fields=['status']
) }}
