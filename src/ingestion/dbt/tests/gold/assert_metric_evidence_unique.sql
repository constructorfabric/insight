{% for evidence in metric_evidence_relations() %}
SELECT
    '{{ evidence.identifier }}' AS evidence_model,
    insight_tenant_id,
    source_key,
    measure_key,
    entity_id,
    metric_date,
    record_id,
    count() AS row_count
FROM {{ evidence }}
GROUP BY insight_tenant_id, source_key, measure_key, entity_id, metric_date, record_id
HAVING count() > 1
{% if not loop.last %}
UNION ALL
{% endif %}
{% endfor %}
