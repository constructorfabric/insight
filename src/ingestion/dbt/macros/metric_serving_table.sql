{% macro metric_serving_query_settings(join_use_nulls=none, query_settings_overrides=none) %}
    {% set settings = {
        'max_memory_usage': 2147483648,
        'max_threads': 2,
        'max_block_size': 32768,
        'max_insert_block_size': 32768,
        'min_insert_block_size_rows': 32768,
        'min_insert_block_size_bytes': 16777216,
        'max_partitions_per_insert_block': 512,
        'max_bytes_before_external_sort': 268435456,
        'max_bytes_in_join': 268435456,
        'join_algorithm': 'auto'
    } %}
    {% if join_use_nulls is not none %}
        {% do settings.update({'join_use_nulls': join_use_nulls}) %}
    {% endif %}
    {# A model whose inputs outgrew the shared ceiling raises its own rather
       than lifting it for every serving table: the cap is what keeps one heavy
       build from starving the rest of the gold run. #}
    {% if query_settings_overrides %}
        {% do settings.update(query_settings_overrides) %}
    {% endif %}
    {# INVARIANT: ClickHouse compares this limit with the memory of the whole
       query, not of the aggregation. Keep it well above max_bytes_in_join: with
       less room, the aggregation spills one part for each block, and the merge
       of many parts needs more memory than the spill frees. #}
    {% do settings.setdefault('max_bytes_before_external_group_by', settings['max_memory_usage'] // 4) %}
    {{ return(instance_query_settings(settings)) }}
{% endmacro %}

{% macro metric_serving_table(include_record_id, join_use_nulls=none, query_settings_overrides=none) %}
    {% set order_by = [
        'insight_tenant_id',
        'source_key',
        'entity_type',
        'entity_id',
        'measure_key',
        'metric_date'
    ] %}
    {% if include_record_id %}
        {% do order_by.append('record_id') %}
    {% endif %}
    {{ config(
        materialized='table',
        engine=insight_engine('MergeTree'),
        order_by=order_by,
        partition_by='toYYYYMM(metric_date)',
        schema=var('gold_database'),
        tags=['gold'],
        query_settings=metric_serving_query_settings(
            join_use_nulls=join_use_nulls,
            query_settings_overrides=query_settings_overrides
        )
    ) }}
{% endmacro %}

{% macro metric_evidence_table(join_use_nulls=none, query_settings_overrides=none) %}
    {{ metric_serving_table(
        true,
        join_use_nulls=join_use_nulls,
        query_settings_overrides=query_settings_overrides
    ) }}
{% endmacro %}

{% macro metric_observations_table() %}
    {{ metric_serving_table(false) }}
{% endmacro %}
