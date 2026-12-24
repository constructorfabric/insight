{% macro fields_history(snapshot_ref, entity_id_col, fields, fields_raw_data=[]) %}
{#
  Generates a field-level change log from a snapshot model.
  One row per changed field per version transition.

  Args:
    snapshot_ref:    ref() to the snapshot incremental model
    entity_id_col:   column name for the entity identifier
    fields:          list of top-level column names to track
    fields_raw_data: list of field names inside `raw_data` JSON column to track
                     (extracted via JSONExtractString; missing keys yield '')

  Output columns:
    entity_id, insight_tenant_id, insight_source_id, field_name, old_value, new_value, updated_at

  Note: field_name values from both lists appear without prefixes — consumers
  do not distinguish between top-level and raw_data fields.
#}

{% set all_fields = fields + fields_raw_data %}

{#-
  One read of the snapshot, shaped as spillable GROUP BY aggregation like
  fields_history_raw: each entity's versions diff in arrays, then explode.
-#}
WITH timelines AS (
    {#- INVARIANT: unique_key names one entity of one tenant and source, so any() is exact. #}
    SELECT
        any({{ entity_id_col }}) AS entity_id,
        any(insight_tenant_id) AS insight_tenant_id,
        any(insight_source_id) AS insight_source_id,
        arraySort(v -> v.1, groupArray((
            _tracked_at,
            {#- INVARIANT: NULL reads as '', as an absent key does in fields_history_raw;
                a NULL compares as neither equal nor unequal, which drops the change. #}
            [
                {% for f in fields %}
                ifNull(toString({{ f }}), ''){{ ',' if not loop.last or fields_raw_data }}
                {% endfor %}
                {% for f in fields_raw_data %}
                JSONExtractString(ifNull(toString(raw_data), '{}'), '{{ f }}'){{ ',' if not loop.last }}
                {% endfor %}
            ]
        ))) AS versions
    FROM {{ snapshot_ref }}
    GROUP BY unique_key
),

-- INVARIANT: the first version diffs against '' in every field, so a field
-- present from the start records its arrival and an empty one records nothing.
transitions AS (
    SELECT
        entity_id,
        insight_tenant_id,
        insight_source_id,
        version.1 AS updated_at,
        previous AS old_values,
        version.2 AS new_values
    FROM timelines
    ARRAY JOIN
        versions AS version,
        arrayPopBack(arrayPushFront(
            arrayMap(v -> v.2, versions), arrayWithConstant({{ all_fields | length }}, '')
        )) AS previous
)

SELECT
    entity_id,
    insight_tenant_id,
    insight_source_id,
    change.1 AS field_name,
    change.2 AS old_value,
    change.3 AS new_value,
    updated_at
FROM transitions
ARRAY JOIN arrayFilter(c -> c.2 != c.3,
    arrayZip([{% for f in all_fields %}'{{ f }}'{{ ', ' if not loop.last }}{% endfor %}], old_values, new_values)) AS change

{% endmacro %}


{% macro fields_history_raw(snapshot_ref, entity_id_col, exclude_keys=[]) %}
{#
  Field-level change log over every key of the snapshot's `raw_data` payload,
  without naming the fields. One row per changed field per version transition.

  Args:
    snapshot_ref:  ref() to the snapshot incremental model
    entity_id_col: column name for the entity identifier
    exclude_keys:  keys to leave untracked

  Output columns:
    entity_id, insight_tenant_id, insight_source_id, field_name, old_value, new_value, updated_at

  Pair this with snapshot(check_raw_data_all=true) and the same exclude_keys: a
  field only carries a correct change timestamp if the snapshot versions on it.
#}

{#-
  Shaped as spillable GROUP BY aggregation, not window functions: aggregation
  state spills to disk under max_bytes_before_external_group_by, window sort
  state cannot spill and holds the whole exploded relation in memory.
-#}
WITH entity_versions AS (
    SELECT
        unique_key,
        arraySort(groupArray(_tracked_at)) AS version_times
    FROM {{ snapshot_ref }}
    GROUP BY unique_key
),

-- One (entity, field) group with the value at every version carrying the key.
-- Exploding pairs before grouping keeps the wide `raw_data` payload out of the
-- ARRAY JOIN output: replicating it once per key is what costs gigabytes.
field_values AS (
    SELECT
        unique_key,
        any({{ entity_id_col }}) AS entity_id,
        any(insight_tenant_id) AS insight_tenant_id,
        any(insight_source_id) AS insight_source_id,
        pair.1 AS field_name,
        CAST(groupArray((_tracked_at, pair.2)), 'Map(DateTime, String)') AS value_at
    FROM {{ snapshot_ref }}
    ARRAY JOIN CAST({{ raw_data_fields(exclude_keys) }}, 'Array(Tuple(String, String))') AS pair
    GROUP BY unique_key, field_name
),

-- INVARIANT: an absent key reads as '' — the timeline spans every version of
-- the entity, so a version that stops carrying the key diffs as a change to ''
-- and the first version diffs against '', both matching fields_history.
timelines AS (
    SELECT
        f.entity_id AS entity_id,
        f.insight_tenant_id AS insight_tenant_id,
        f.insight_source_id AS insight_source_id,
        f.field_name AS field_name,
        e.version_times AS times,
        arrayMap(t -> f.value_at[t], e.version_times) AS vals
    FROM field_values f
    INNER JOIN entity_versions e ON f.unique_key = e.unique_key
)

SELECT
    entity_id,
    insight_tenant_id,
    insight_source_id,
    field_name,
    change.1 AS old_value,
    change.2 AS new_value,
    change.3 AS updated_at
FROM timelines
ARRAY JOIN arrayFilter(c -> c.1 != c.2,
    arrayMap(i -> (if(i = 1, '', vals[i - 1]), vals[i], times[i]), arrayEnumerate(vals))) AS change

{% endmacro %}
