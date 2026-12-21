{% macro sonarqube_batch_size() %}
    {{ return(40) }}
{% endmacro %}

{% macro sonarqube_keys(rows) %}
    {% for row in rows %}
        ({% for field in row[:5] %}unhex('{{ field }}'){% if not loop.last %}, {% endif %}{% endfor %})
        {% if not loop.last %}, {% endif %}
    {% else %}
        ('', '', '', '', '')
    {% endfor %}
{% endmacro %}

{% macro sonarqube_windows(rows) %}
    (
    {% for row in rows %}
        b._airbyte_extracted_at BETWEEN fromUnixTimestamp64Milli({{ row[5] | int }})
            AND fromUnixTimestamp64Milli({{ row[6] | int }})
        {% if not loop.last %}OR{% endif %}
    {% else %}
        false
    {% endfor %}
    )
{% endmacro %}

{% macro sonarqube_pending(target, kind, exhausted=false) %}
    {% set grain = 'insight_tenant_id, insight_source_id, project_key, branch, analysis_id' %}
    WITH inserts AS (
        SELECT
            {{ grain }},
            _airbyte_extracted_at,
            _version,
            count() AS staged
        FROM {{ target }}
        GROUP BY {{ grain }}, _airbyte_extracted_at, _version
    ),

    counts AS (
        SELECT
            {{ grain }},
            _airbyte_extracted_at AS snapshot_extracted_at,
            max(staged) AS actual
        FROM inserts
        GROUP BY {{ grain }}, _airbyte_extracted_at
    )

    SELECT
        s.insight_tenant_id AS insight_tenant_id,
        s.insight_source_id AS insight_source_id,
        s.project_key AS project_key,
        s.branch AS branch,
        s.analysis_id AS analysis_id,
        concat(s.unique_key, '-{{ kind }}') AS attempt_key,
        s.first_{{ kind }}_at AS first_at,
        s.snapshot_extracted_at AS snapshot_extracted_at,
        s.expected_{{ kind }}s AS expected,
        ifNull(c.actual, 0) AS actual_count,
        ifNull(a.attempts, 0) AS attempt_count
    FROM {{ ref('sonarqube__snapshots') }} AS s FINAL
    LEFT JOIN counts AS c
        USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id, snapshot_extracted_at)
    LEFT JOIN {{ ref('sonarqube__attempts') }} AS a FINAL
        ON a.unique_key = concat(s.unique_key, '-{{ kind }}')
        AND a.snapshot_extracted_at = s.snapshot_extracted_at
    WHERE s.snapshot_status = 'complete' AND expected > actual_count
        AND attempt_count {% if exhausted %}>= 3{% else %}< 3{% endif %}
    {% if not exhausted %}
    ORDER BY snapshot_extracted_at, attempt_key
    LIMIT {{ sonarqube_batch_size() }}
    {% endif %}
{% endmacro %}

{% macro sonarqube_start_attempt(kind) %}
    {% if is_incremental() %}
        INSERT INTO {{ ref('sonarqube__attempts') }}
            (insight_tenant_id, insight_source_id, unique_key, snapshot_extracted_at, attempts, _version)
        SELECT
            insight_tenant_id,
            insight_source_id,
            attempt_key,
            snapshot_extracted_at,
            attempt_count + 1,
            toUInt64(toUnixTimestamp64Micro(now64(6)))
        FROM ({{ sonarqube_pending(this, kind) }})
    {% endif %}
{% endmacro %}

{% macro sonarqube_batch(kind) %}
    {% set query %}
        SELECT
            hex(insight_tenant_id),
            hex(insight_source_id),
            hex(project_key),
            hex(branch),
            hex(analysis_id),
            toUnixTimestamp64Milli(first_at),
            toUnixTimestamp64Milli(snapshot_extracted_at)
        FROM ({{ sonarqube_pending(this, kind) }})
    {% endset %}
    {% if is_incremental() %}
        {{ return(run_query(query).rows) }}
    {% endif %}
{% endmacro %}
