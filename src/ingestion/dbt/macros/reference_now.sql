{% macro reference_now() %}
    {%- set pinned = var('reference_time') | string | trim -%}
    {%- if not pinned -%}
        now()
    {%- elif modules.re.fullmatch('[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}:[0-9]{2}', pinned) -%}
        {%- do modules.datetime.datetime.strptime(pinned, '%Y-%m-%d %H:%M:%S') -%}
        toDateTime('{{ pinned }}', 'UTC')
    {%- else -%}
        {{ exceptions.raise_compiler_error("reference_time must be 'YYYY-MM-DD hh:mm:ss' UTC or empty, got: " ~ pinned) }}
    {%- endif -%}
{% endmacro %}
