{#
  The live operator decisions of one standardized field, for a CTE body.
  `field_value_map_decisions` gives one row per source key,
  `field_value_default_decisions` one row per source.

  INVARIANT: the latest row per key first, the tombstone and domain filter
  after. unique_key includes recorded_at, so a retraction (is_deleted=1) or a
  typo is a NEWER separate row: a filter before LIMIT 1 BY would bring the older
  live decision back. A key whose newest row is a tombstone or outside the
  domain classifies as unmapped; `assert_field_values_are_canonical` reports the
  typo row itself.
#}
{% macro field_value_domain(field) -%}
    {{ return({
        'issue_type': "'bug', 'task', 'unknown'",
        'resolution': "'fixed', 'duplicate', 'wontfix', 'unknown'",
        'status_kind': "'cancelled', 'verification', 'unknown'",
    }[field]) }}
{%- endmacro %}

{% macro field_value_map_decisions(field) -%}
    SELECT
        insight_tenant_id,
        insight_source_id,
        source_key,
        target_value
    FROM (
        SELECT
            insight_tenant_id,
            insight_source_id,
            source_key,
            target_value,
            is_deleted
        FROM {{ source('config', 'field_value_map') }} FINAL
        WHERE field = '{{ field }}'
          AND valid_from <= now64(3)
        ORDER BY valid_from DESC, recorded_at DESC
        LIMIT 1 BY insight_tenant_id, insight_source_id, source_key
    )
    WHERE is_deleted = 0
      AND target_value IN ({{ field_value_domain(field) }})
{%- endmacro %}

{% macro field_value_default_decisions(field) -%}
    SELECT
        insight_tenant_id,
        insight_source_id,
        default_value
    FROM (
        SELECT
            insight_tenant_id,
            insight_source_id,
            default_value,
            is_deleted
        FROM {{ source('config', 'field_value_defaults') }} FINAL
        WHERE field = '{{ field }}'
          AND valid_from <= now64(3)
        ORDER BY valid_from DESC, recorded_at DESC
        LIMIT 1 BY insight_tenant_id, insight_source_id
    )
    WHERE is_deleted = 0
      AND default_value IN ({{ field_value_domain(field) }})
{%- endmacro %}
