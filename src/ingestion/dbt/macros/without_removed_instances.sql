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

{#-
  without_removed_data_sources(relation)

  `without_removed_instances` for a class table, which holds the rows of several connectors.
  A reader of a class with `full_refresh=false` needs it: a rebuild does not change that class.

  INVARIANT: such a class names the connector of a row in `data_source`, as `insight_`
  and the connector name with `_` for `-`. Two connectors can use the same source id.
-#}
{% macro without_removed_data_sources(relation) -%}
(
            SELECT * FROM {{ relation }}
            WHERE (ifNull(toString(insight_tenant_id), ''), ifNull(toString(insight_source_id), ''), data_source) NOT IN (
                SELECT insight_tenant_id, source_id, concat('insight_', replaceAll(connector, '-', '_'))
                FROM {{ source('ingestion_history', 'connector_removals') }} FINAL
                WHERE removed
            )
        )
{%- endmacro %}
