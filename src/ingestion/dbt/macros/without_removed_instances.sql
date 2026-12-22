{#-
  without_removed_instances(relation, connectors, source_id_column='insight_source_id')

  The rows of `relation`, as a subquery, without those of an instance that reconcile
  removed (`ingestion_history.connector_removals`). `connectors` are the names the
  relation can hold rows of; a name that is no connector matches no record.

  INVARIANT: an identity arm stores `toUUID(UUIDNumToString(sipHash128(source_id)))`
  in place of the source id, so a record matches on both forms.
  INVARIANT: a missing table fails the build. A silent skip would count removed data.
-#}
{% macro without_removed_instances(relation, connectors, source_id_column='insight_source_id') -%}
(
            SELECT * FROM {{ relation }}
            WHERE (ifNull(toString(insight_tenant_id), ''), ifNull(toString({{ source_id_column }}), '')) NOT IN (
                SELECT
                    insight_tenant_id,
                    arrayJoin([source_id, UUIDNumToString(sipHash128(source_id))])
                FROM {{ source('ingestion_history', 'connector_removals') }} FINAL
                WHERE removed AND connector IN ('{{ connectors | join("', '") }}')
            )
        )
{%- endmacro %}
