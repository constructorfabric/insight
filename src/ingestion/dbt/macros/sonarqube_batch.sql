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

{% macro sonarqube_silver_batch(relation, silver=false, single=false) %}
    {% set keys = ['insight_tenant_id', 'insight_source_id', 'project_key', 'branch', 'analysis_id'] %}
    {% set query %}
        WITH incoming AS (
            {{ sonarqube_inserts(relation, silver) }}
        ),

        stored AS (
            {{ sonarqube_inserts(this, true) }}
        )

        SELECT
            {% if single %}
            candidate.first_key
            {% else %}
            {% for key in keys %}hex(candidate.{{ key }}), {% endfor %}
            hex(candidate.first_key),
            hex(candidate.last_key)
            {% endif %}
        FROM incoming AS candidate
        LEFT JOIN stored USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
        {{ silver_incremental_watermark(keys, always_reread='candidate.row_count > ifNull(stored.row_count, 0)') }}
        ORDER BY candidate._version, candidate.first_key
        LIMIT {{ 8192 if single else sonarqube_batch_size() }}
    {% endset %}
    {% if single %}
        {{ return('WHERE unique_key IN (' ~ query ~ ')') }}
    {% endif %}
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
        {% set tag = 'silver:' ~ model.name %}
        {% set producers = [] %}
        {% for node in graph.nodes.values() if node.resource_type == 'model' and tag in node.tags %}
            {% do producers.append(node.unique_id) %}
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
