-- depends_on: {{ ref('bamboohr__person_attribute_claims') }}
-- depends_on: {{ ref('ms_entra__person_attribute_claims') }}
-- depends_on: {{ ref('active_directory__person_attribute_claims') }}

{{ config(
    materialized='incremental',
    incremental_strategy='delete+insert',
    unique_key='unique_key',
    schema='silver',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    settings={'allow_nullable_key': 1},
    tags=['silver']
) }}

SELECT candidate.*
FROM (
    {{ union_by_tag('silver:class_person_attribute_claims') }}
) AS candidate
{{ silver_incremental_watermark(['insight_tenant_id', 'insight_source_id', 'insight_source_type']) }}
