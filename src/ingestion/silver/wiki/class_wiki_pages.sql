{{ config(
    materialized='incremental',
    incremental_strategy='delete+insert',
    unique_key='unique_key',
    schema='silver',
    engine=insight_engine('ReplacingMergeTree', '_version'),
    order_by=['unique_key'],
    settings={'allow_nullable_key': 1},
    query_settings={'join_algorithm': 'hash'},
    tags=['silver']
) }}

-- depends_on: {{ ref('confluence__wiki_pages') }}
-- depends_on: {{ ref('outline__wiki_pages') }}

SELECT candidate.* FROM (
    {{ union_by_tag('silver:class_wiki_pages') }}
) AS candidate
{{ silver_incremental_watermark(['insight_tenant_id', 'insight_source_id', 'data_source']) }}
