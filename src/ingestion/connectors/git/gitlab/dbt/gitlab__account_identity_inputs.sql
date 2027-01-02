{{ config(
    materialized='incremental',
    incremental_strategy='append',
    schema='staging',
    tags=['gitlab', 'silver', 'silver:identity_inputs']
) }}

{{ identity_inputs_from_history(
    fields_history_ref=ref('gitlab__accounts_fields_history'),
    source_type='gitlab',
    identity_fields=[],
    deactivation_condition="field_name = 'status' AND new_value != 'active'"
) }}
