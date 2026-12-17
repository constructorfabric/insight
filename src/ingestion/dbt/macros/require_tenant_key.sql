{% macro _require_tenant_key(keys, caller_name) -%}
{#- INVARIANT: a key list without the tenant shares one watermark between tenants, and one tenant loses rows. -#}
{%- set found = namespace(tenant=false) -%}
{%- for key in keys -%}
    {%- if 'insight_tenant_id' in key or key == 'unique_key' -%}{%- set found.tenant = true -%}{%- endif -%}
{%- endfor -%}
{%- if not found.tenant -%}
    {{ exceptions.raise_compiler_error(caller_name ~ ' keys must include insight_tenant_id or unique_key: ' ~ keys) }}
{%- endif -%}
{%- endmacro %}
