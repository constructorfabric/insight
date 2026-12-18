WITH evidence AS (
    SELECT
        database,
        table
    FROM values('database String, table String',
        {% for relation in metric_evidence_relations() %}
        ('{{ relation.schema }}', '{{ relation.identifier }}'){% if not loop.last %},{% endif %}
        {% endfor %}
    )
),

required_columns AS (
    SELECT
        name,
        expected_type
    FROM values('name String, expected_type String',
        ('insight_tenant_id', 'String'),
        ('source_key', 'String'),
        ('entity_type', 'String'),
        ('entity_id', 'String'),
        ('account_source_type', 'String'),
        ('account_source_id', 'String'),
        ('account_id', 'String'),
        ('metric_date', 'Date'),
        ('observed_at', 'Nullable(DateTime64(3))'),
        ('measure_key', 'String'),
        ('record_id', 'String'),
        ('record_kind', 'String'),
        ('granularity', 'String'),
        ('record_label', 'String'),
        ('contribution', 'Nullable(Float64)'),
        ('subject_key', 'Nullable(String)'),
        ('dimensions', 'Array(Tuple(key String, value String, label Nullable(String)))'),
        ('details', 'Map(String, String)')
    )
)

SELECT
    database,
    table,
    name,
    expected_type
FROM evidence
CROSS JOIN required_columns
WHERE (database, table, name, expected_type) NOT IN (
    SELECT database, table, name, type
    FROM system.columns
    WHERE (database, table) IN (SELECT database, table FROM evidence)
)
