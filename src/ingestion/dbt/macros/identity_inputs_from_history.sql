{% macro identity_inputs_from_history(
    fields_history_ref,
    source_type,
    identity_fields,
    deactivation_condition=none,
    roster_membership=none,
    person_profile_fields=none
) %}
{#- The one GROUP BY below holds every observation; let it spill like fields_history. -#}
{{ config(query_settings=instance_query_settings({'max_bytes_before_external_group_by': 268435456})) }}
{% if roster_membership is none %}
    {% set roster_membership_kind = 'none' %}
    {% set roster_active_condition = none %}
    {% set roster_inactive_condition = none %}
{% elif roster_membership is not mapping %}
    {{ exceptions.raise_compiler_error("roster_membership must be a mapping with kind 'implicit_active' or 'explicit_state'") }}
{% else %}
    {% set roster_membership_kind = roster_membership.get('kind') %}
    {% if roster_membership_kind == 'implicit_active' %}
        {% if roster_membership.get('active_when') is not none or roster_membership.get('inactive_when') is not none %}
            {{ exceptions.raise_compiler_error("implicit_active roster_membership must not define active_when or inactive_when") }}
        {% endif %}
        {% set roster_active_condition = 'true' %}
        {% set roster_inactive_condition = none %}
    {% elif roster_membership_kind == 'explicit_state' %}
        {% set roster_active_condition = roster_membership.get('active_when') %}
        {% set roster_inactive_condition = roster_membership.get('inactive_when') %}
        {% if roster_active_condition is not string or not roster_active_condition %}
            {{ exceptions.raise_compiler_error("explicit_state roster_membership requires a non-empty active_when SQL expression") }}
        {% endif %}
        {% if roster_inactive_condition is not string or not roster_inactive_condition %}
            {{ exceptions.raise_compiler_error("explicit_state roster_membership requires a non-empty inactive_when SQL expression") }}
        {% endif %}
    {% else %}
        {{ exceptions.raise_compiler_error("roster_membership.kind must be 'implicit_active' or 'explicit_state'") }}
    {% endif %}
{% endif %}
{% if roster_membership_kind == 'none' %}
    {% if person_profile_fields is not none %}
        {{ exceptions.raise_compiler_error("person_profile_fields requires roster_membership") }}
    {% endif %}
    {% set person_profile_fields = [] %}
{% elif person_profile_fields is none or person_profile_fields is string or person_profile_fields is mapping or not person_profile_fields %}
    {{ exceptions.raise_compiler_error("roster emitters must declare person_profile_fields as a list of identity value types") }}
{% else %}
    {% set identity_value_types = identity_fields | map(attribute='value_type') | list %}
    {% for profile_field in person_profile_fields %}
        {% if profile_field is not string or profile_field not in identity_value_types or profile_field in ['parent_email', 'parent_id', 'parent_person_id'] %}
            {{ exceptions.raise_compiler_error("person_profile_fields entries must name declared identity value types") }}
        {% endif %}
    {% endfor %}
{% endif %}
{#
  Generates identity_inputs rows from a fields_history model.
  Produces UPSERT rows for non-empty identity field changes, and DELETE rows
  for all identity fields when a deactivation condition is met. Roster profile
  fields additionally emit a DELETE when their source value is cleared.

  Roster emitters also produce `roster_membership` and explicitly allowlisted,
  source-qualified `person_*` profile claims. Those claims keep activity
  observations on the same source account from becoming the canonical person
  profile without exposing every identity field through the people API.

  In addition, every activity in history yields a `value_type='id'`
  observation carrying `value = entity_id` (= source_account_id); this
  is the ADR-0002 canonical binding row, emitted by the macro so every
  connector contributes it uniformly without repeating boilerplate.

  Designed for incremental models: when is_incremental() is true, only
  processes fields_history rows newer than the last _synced_at of the same
  tenant and source instance in the target.

  Args:
    fields_history_ref:     ref() to the fields_history model
    source_type:            insight_source_type value (e.g., 'bamboohr', 'zoom')
    identity_fields:        list of dicts with keys:
                              - field: source field name in fields_history (e.g., 'workEmail')
                              - value_type: persons value_type (e.g., 'email',
                                'employee_id', 'display_name'). The implicit
                                `value_type='id'` row is emitted in addition to
                                whatever is listed here — do not repeat it.
                              - value_field_name: fully-qualified field path
                                (e.g., 'bronze_bamboohr.employees.workEmail')
                            An empty list emits the `id` binding rows only.
    deactivation_condition: optional SQL expression evaluated against a
                            fields_history row. A matching row deletes that
                            source account's identity inputs; it does not change
                            roster membership.
    roster_membership: optional mapping that enables roster and canonical
                       profile claims. Supported kinds:
                         - implicit_active: every observed account is active;
                           absence is not interpreted as departure.
                         - explicit_state: active_when and inactive_when SQL
                           expressions define membership lifecycle events.
    person_profile_fields: identity value types the roster adapter allows into
                           the canonical people profile. Required when
                           roster_membership is configured; forbidden otherwise.

  Output columns (match identity_inputs schema):
    unique_key, insight_tenant_id, insight_source_id, insight_source_type,
    source_account_id, value_type, value, value_field_name, operation_type,
    _synced_at, _version

  Types:
    `insight_tenant_id` is the canonical tenant UUID Bronze is stamped with;
    `insight_source_id` is derived from the raw `insight_source_id` string via sipHash128.
    `_synced_at` is emitted as DateTime64(3). All three match what the seed-
    style identity inputs (seed_identity_inputs_from_cursor /
    _from_claude_admin) emit so the `silver/_shared/identity_inputs.sql`
    UNION ALL type-checks — ClickHouse 25.3 rejects UNION across UUID and
    String with error code 386 NO_COMMON_TYPE.

  unique_key is
  `{tenant}-{insight_source_id}-{source_type}-{source_account_id}-{value_type}-{operation}-{updated_at_ms}`
  — uniquely identifies one observation event. insight_source_id is part of the key:
  two connections under one tenant can legitimately hold the same entity_id
  (numeric vendor ids collide across hosts), and without it the silver RMT
  would silently keep one scope's row and drop the other's. RMT(_version)
  deduplicates true duplicates (same observation re-emitted) on background
  merge.
#}

WITH history AS (
    SELECT *
    FROM {{ fields_history_ref }}
    {% if is_incremental() %}
    WHERE updated_at > {{ instance_incremental_watermark(
        '_synced_at',
        [tenant_uuid('insight_tenant_id'), "toUUID(UUIDNumToString(sipHash128(coalesce(insight_source_id, ''))))"],
        ['insight_tenant_id', 'insight_source_id']
    ) }}
    {% endif %}
),

{% if roster_inactive_condition is not none %}
roster_inactivations AS (
    SELECT insight_tenant_id, insight_source_id, entity_id, updated_at
    FROM history
    WHERE ({{ roster_inactive_condition }})
      AND entity_id IS NOT NULL AND entity_id != ''
),
{% endif %}

-- Conditions are SQL over history columns: evaluate them before any alias can
-- shadow a column name.
-- A row without an account key can never bind (the persons-seed fails the
-- whole run on a NULL source_account_id).
flagged AS (
    SELECT
        *,
        {% if deactivation_condition is none %}false{% else %}({{ deactivation_condition }}){% endif %} AS _deactivates,
        {% if roster_membership_kind != 'none' %}
        ({{ roster_active_condition }}) AS _roster_active,
        {% if roster_inactive_condition is none %}
        false AS _roster_inactive,
        false AS _roster_inactivated
        {% else %}
        ({{ roster_inactive_condition }}) AS _roster_inactive,
        (insight_tenant_id, insight_source_id, entity_id, updated_at) IN (SELECT * FROM roster_inactivations) AS _roster_inactivated
        {% endif %}
        {% else %}
        false AS _roster_active,
        false AS _roster_inactive,
        false AS _roster_inactivated
        {% endif %}
    FROM history
    WHERE entity_id IS NOT NULL AND entity_id != ''
),

{#-
  Every observation a history row can carry, by name, as
  (key value_type, value_type, value_field_name, operation, key suffix).
  Rows carry the kind's position in this list: grouping by a small integer is
  much cheaper than by the strings it names. `kind` maps each name to its
  position, so the SQL never spells a position out.
-#}
{% set named_kinds = [
    ('id_upsert', ('id', 'id', source_type ~ '.entity_id', 'UPSERT', '')),
    ('id_delete', ('id', 'id', source_type ~ '.entity_id', 'DELETE', '')),
    ('roster_upsert', ('roster_membership', 'roster_membership', source_type ~ '.roster_membership', 'UPSERT', '')),
    ('roster_delete', ('roster_membership', 'roster_membership', source_type ~ '.roster_membership', 'DELETE', '')),
] %}
{% for f in identity_fields %}
    {% set field = 'field_' ~ loop.index0 %}
    {% do named_kinds.append((field ~ '_delete', (f.value_type, f.value_type, f.value_field_name, 'DELETE', ''))) %}
    {% do named_kinds.append((field ~ '_upsert', (f.value_type, f.value_type, f.value_field_name, 'UPSERT', ''))) %}
    {% do named_kinds.append((field ~ '_profile_upsert', (f.value_type, 'person_' ~ f.value_type, f.value_field_name, 'UPSERT', '-person-profile'))) %}
    {% do named_kinds.append((field ~ '_profile_delete', (f.value_type, 'person_' ~ f.value_type, f.value_field_name, 'DELETE', '-person-profile'))) %}
{% endfor %}
{% set observation_kinds = [] %}
{% set kind = {} %}
{% for name, observation in named_kinds %}
    {% do observation_kinds.append(observation) %}
    {% do kind.update({name: loop.index}) %}
{% endfor %}

-- One read of history: each row expands to the observations it carries.
-- GROUP BY: several history rows at one instant (several fields changing, or
-- one member seen as several entities, e.g. a GitHub member of two configured
-- orgs) are ONE observation, not several rows sharing a unique_key. Not
-- DISTINCT: its final step runs on one thread.
observations AS (
    SELECT
        h.insight_tenant_id AS tenant_raw,
        h.insight_source_id AS source_raw,
        h.entity_id AS account_id,
        h.updated_at AS observed_at,
        o.1 AS kind,
        o.2 AS out_value
    FROM flagged AS h
    ARRAY JOIN arrayConcat(
        -- ADR-0002 binding row from every activity.
        [(toUInt16({{ kind['id_upsert'] }}), h.entity_id)],
        -- Deactivation deletes the binding and every identity field.
        if(h._deactivates, [
            (toUInt16({{ kind['id_delete'] }}), '')
            {% for f in identity_fields %}
            , (toUInt16({{ kind['field_' ~ loop.index0 ~ '_delete'] }}), '')
            {% endfor %}
        ], []),
        {% for f in identity_fields %}
        {% set field = 'field_' ~ loop.index0 %}
        -- A cleared field emits no identity delete; a roster profile field
        -- publishes the clear as a person profile delete.
        if(h.field_name = '{{ f.field }}' AND h.new_value != '',
            [(toUInt16({{ kind[field ~ '_upsert'] }}), h.new_value)], []),
        {% if f.value_type in person_profile_fields %}
        if(h.field_name = '{{ f.field }}',
            [(if(h.new_value = '', toUInt16({{ kind[field ~ '_profile_delete'] }}), toUInt16({{ kind[field ~ '_profile_upsert'] }})), h.new_value)], []),
        {% endif %}
        {% endfor %}
        if(h._roster_active AND NOT h._roster_inactivated, [(toUInt16({{ kind['roster_upsert'] }}), 'active')], []),
        if(h._roster_inactive, [(toUInt16({{ kind['roster_delete'] }}), '')], [])
    ) AS o
    GROUP BY tenant_raw, source_raw, account_id, observed_at, kind, out_value
)

SELECT
    CAST(concat(
        coalesce(tenant_raw, ''), '-',
        coalesce(source_raw, ''), '-',
        '{{ source_type }}', '-',
        coalesce(account_id, ''), '-',
        {{ _observation_kind_column(observation_kinds, 0) }}, '-',
        {{ _observation_kind_column(observation_kinds, 3) }}, '-',
        toString(toUnixTimestamp64Milli(toDateTime64(observed_at, 3))),
        {{ _observation_kind_column(observation_kinds, 4) }}
    ) AS String) AS unique_key,
    {{ tenant_uuid('tenant_raw') }} AS insight_tenant_id,
    toUUID(UUIDNumToString(sipHash128(coalesce(source_raw, '')))) AS insight_source_id,
    '{{ source_type }}' AS insight_source_type,
    account_id AS source_account_id,
    {{ _observation_kind_column(observation_kinds, 1) }} AS value_type,
    out_value AS value,
    {{ _observation_kind_column(observation_kinds, 2) }} AS value_field_name,
    {{ _observation_kind_column(observation_kinds, 3) }} AS operation_type,
    toDateTime64(observed_at, 3) AS _synced_at,
    toUnixTimestamp64Milli(toDateTime64(observed_at, 3)) AS _version
FROM observations

{% endmacro %}

{% macro _observation_kind_column(observation_kinds, position) -%}
[{% for k in observation_kinds %}'{{ k[position] }}'{{ ', ' if not loop.last }}{% endfor %}][kind]
{%- endmacro %}
