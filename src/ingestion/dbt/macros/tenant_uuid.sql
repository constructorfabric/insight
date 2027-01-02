{#-
  The canonical tenant UUID a Bronze row is stamped with, typed. A missing
  tenant, the nil UUID or a value that is not a UUID fails the build: no row
  may resolve under a tenant nobody signs in to.
-#}
{% macro tenant_uuid(tenant_col) -%}
    {%- set value = "ifNull(toString(" ~ tenant_col ~ "), '')" -%}
    toUUID(if({{ value }} = '00000000-0000-0000-0000-000000000000', '', {{ value }}))
{%- endmacro %}
