{% macro metric_evidence_relations() %}
    {{ return([
        ref('ai_cost_metric_evidence'),
        ref('ai_metric_evidence'),
        ref('ci_metric_evidence'),
        ref('collab_metric_evidence'),
        ref('git_metric_evidence'),
        ref('task_metric_evidence'),
        ref('wiki_metric_evidence')
    ]) }}
{% endmacro %}
