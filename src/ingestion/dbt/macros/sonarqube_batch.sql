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

{% macro sonarqube_ranges(silver=false) %}
    {% set grain = 'insight_tenant_id, insight_source_id, project_key, branch, analysis_id, _version' %}
    {% if silver %}
        {% set grain = grain ~ ', _copied_at' %}
    {% endif %}
    {{ return('SELECT ' ~ grain ~ ', min(unique_key), max(unique_key), count() GROUP BY ' ~ grain) }}
{% endmacro %}

{% macro sonarqube_add_ranges() %}
    {% set installed %}
        SELECT 1 FROM system.tables
        WHERE database = 'staging' AND name = '{{ this.identifier }}'
            AND position(create_table_query, 'PROJECTION sq_ranges') > 0
    {% endset %}
    {% if is_incremental() and not run_query(installed).rows %}
        {% do run_query("ALTER TABLE " ~ this ~ " MODIFY SETTING deduplicate_merge_projection_mode = 'rebuild'") %}
        {% do run_query("ALTER TABLE " ~ this ~ " ADD PROJECTION IF NOT EXISTS sq_ranges (" ~ sonarqube_ranges() ~ ")") %}
        ALTER TABLE {{ this }} MATERIALIZE PROJECTION sq_ranges
    {% endif %}
{% endmacro %}

{% macro sonarqube_silver_projections() %}
    {{ return([
        {'name': 'sq_ranges', 'query': sonarqube_ranges(true)},
        {'name': 'sq_versions', 'query': 'SELECT insight_tenant_id, insight_source_id, project_key, branch, analysis_id, max(_version) '
            ~ 'GROUP BY insight_tenant_id, insight_source_id, project_key, branch, analysis_id'}
    ]) }}
{% endmacro %}

{% macro sonarqube_inserts(relation, silver) %}
    {% set grain = 'insight_tenant_id, insight_source_id, project_key, branch, analysis_id' %}
    SELECT
        {{ grain }},
        max(version) AS _version,
        argMax(size, (version, size)) AS row_count,
        min(first_key) AS first_key,
        max(last_key) AS last_key
    FROM (
        SELECT
            {{ grain }},
            _version AS version,
            min(unique_key) AS first_key,
            max(unique_key) AS last_key,
            count() AS size
        FROM {{ relation }}
        GROUP BY {{ grain }}, _version{% if silver %}, _copied_at{% endif %}
    )
    GROUP BY {{ grain }}
{% endmacro %}

{% macro sonarqube_one_row_per_analysis(target) %}
    {{ return(target.identifier in ['class_quality_analyses', 'mtr_quality_project_coverage']) }}
{% endmacro %}

{% macro sonarqube_silver_pending(relation, target, exhausted=false) %}
    {% set keys = ['insight_tenant_id', 'insight_source_id', 'project_key', 'branch', 'analysis_id'] %}
    WITH incoming AS (
        {{ sonarqube_inserts(relation, relation.identifier.startswith('class_')) }}
    ),

    stored AS (
        {{ sonarqube_inserts(target, true) }}
    ),

    pending AS (
        SELECT
            {% for key in keys %}candidate.{{ key }} AS {{ key }},
            {% endfor %}
            candidate.first_key AS first_key,
            candidate.last_key AS last_key,
            candidate._version AS input_version,
            candidate.row_count AS expected,
            ifNull(stored.row_count, 0) AS actual,
            concat(candidate.first_key, '-{{ target.identifier }}') AS attempt_key,
            fromUnixTimestamp64Milli(intDiv(candidate._version, 1000)) AS input_time
        FROM {{ without_removed_instances('incoming', ['sonarqube']) }} AS candidate
        LEFT JOIN stored USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
        {% if exhausted %}
        WHERE candidate._version > ifNull(stored._version, 0) OR expected > actual
        {% else %}
        {{ silver_incremental_watermark(keys, always_reread='candidate.row_count > ifNull(stored.row_count, 0)') }}
        {% endif %}
    ),

    attempts AS (
        SELECT
            insight_tenant_id,
            unique_key,
            argMax(snapshot_extracted_at, _version) AS input_time,
            argMax(attempts, _version) AS attempt_count
        FROM {{ ref('sonarqube__attempts') }}
        WHERE endsWith(unique_key, '-{{ target.identifier }}')
        GROUP BY insight_tenant_id, unique_key
    )

    SELECT
        {% for key in keys %}pending.{{ key }} AS {{ key }},
        {% endfor %}
        first_key,
        last_key,
        expected,
        actual,
        pending.attempt_key AS attempt_key,
        pending.input_time AS input_time,
        ifNull(attempt_count, 0) AS tries
    FROM pending
    LEFT JOIN attempts ON pending.attempt_key = attempts.unique_key AND pending.input_time = attempts.input_time
        AND pending.insight_tenant_id = attempts.insight_tenant_id
    WHERE tries {% if exhausted %}>= 3{% else %}< 3{% endif %}
    {% if not exhausted %}
    ORDER BY input_version, first_key
    LIMIT {{ 8192 if sonarqube_one_row_per_analysis(target) else sonarqube_batch_size() }}
    {% endif %}
{% endmacro %}

{% macro sonarqube_record_copy(relation) %}
    {% if is_incremental() %}
        INSERT INTO {{ ref('sonarqube__attempts') }}
            (insight_tenant_id, insight_source_id, unique_key, snapshot_extracted_at, attempts, _version)
        SELECT
            insight_tenant_id,
            insight_source_id,
            attempt_key,
            input_time,
            tries + 1,
            toUInt64({{ (run_started_at.timestamp() * 1000000) | int }})
        FROM ({{ sonarqube_silver_pending(relation, this) }})
    {% endif %}
{% endmacro %}

{% macro sonarqube_silver_batch(relation) %}
    {% set attempts = ref('sonarqube__attempts') %}
    {% if not is_incremental() %}
        {{ return('') }}
    {% endif %}
    {% if sonarqube_one_row_per_analysis(this) %}
        WHERE unique_key IN (
            SELECT substring(unique_key, 1, length(unique_key) - length('-{{ this.identifier }}'))
            FROM {{ attempts }}
            WHERE _version = {{ (run_started_at.timestamp() * 1000000) | int }}
                AND endsWith(unique_key, '-{{ this.identifier }}')
        )
    {% else %}
        {{ sonarqube_silver_ranges(relation) }}
    {% endif %}
{% endmacro %}

{% macro sonarqube_silver_ranges(relation) %}
    {% set query %}
        SELECT
            hex(insight_tenant_id),
            hex(insight_source_id),
            hex(project_key),
            hex(branch),
            hex(analysis_id),
            hex(first_key),
            hex(last_key)
        FROM ({{ sonarqube_silver_pending(relation, this) }})
    {% endset %}
    {% set rows = run_query(query).rows %}
    WHERE (
        {% for row in rows %}
        unique_key BETWEEN unhex('{{ row[5] }}') AND unhex('{{ row[6] }}')
        {% if not loop.last %}OR{% endif %}
        {% else %}
        false
        {% endfor %}
    )
    AND (insight_tenant_id, insight_source_id, project_key, branch, analysis_id) IN (
        {{ sonarqube_keys(rows) }}
    )
{% endmacro %}

{% macro sonarqube_feeder(relation) %}
    {% if execute %}
        {% set tag = 'silver_batch_feeder:' ~ model.name %}
        {% set union_tag = 'silver:' ~ model.name %}
        {% set producers = [] %}
        {% for node in graph.nodes.values() if node.resource_type == 'model' %}
            {% if union_tag in node.tags %}
                {{ exceptions.raise_compiler_error(node.name ~ ' has tag ' ~ union_tag ~ '. ' ~ model.name ~ ' copies batches from one feeder and cannot accept union contributors.') }}
            {% endif %}
            {% if tag in node.tags %}
                {% do producers.append(node.unique_id) %}
            {% endif %}
        {% endfor %}
        {% if producers != ['model.ingestion.' ~ relation.identifier] %}
            {{ exceptions.raise_compiler_error(tag ~ ' requires exactly one feeder, ' ~ relation.identifier ~ '. Found ' ~ producers | join(', ')) }}
        {% endif %}
        {% if load_relation(relation) is none %}
            {{ exceptions.raise_compiler_error(model.name ~ ' requires ' ~ relation ~ '. Build the SonarQube staging models or exclude unbuildable models.') }}
        {% endif %}
    {% endif %}
    {{ return(relation) }}
{% endmacro %}

{% test sonarqube_grain(model, columns) %}
    SELECT
        {{ columns | join(', ') }}
    FROM {{ model }} FINAL
    GROUP BY {{ columns | join(', ') }}
    HAVING count() > 1
{% endtest %}
