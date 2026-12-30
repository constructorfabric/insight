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

{% macro sonarqube_reset_files() %}
    {% if execute and flags.FULL_REFRESH and 'model.ingestion.class_quality_files' in selected_resources %}
        {% set files = this.incorporate(path={'identifier': 'class_quality_files'}) %}
        {% if load_relation(files) is not none %}
            TRUNCATE TABLE {{ files }}
        {% endif %}
    {% endif %}
{% endmacro %}

{% macro sonarqube_scope() %}
    SELECT
        insight_tenant_id,
        insight_source_id,
        project_key,
        branch,
        analysis_id,
        first_at,
        input_version,
        snapshot_extracted_at
    FROM {{ ref('sonarqube__attempts') }} FINAL
    WHERE model_name = '{{ this.identifier }}'
        AND run_id = '{{ invocation_id }}'
        AND phase = 'started'
{% endmacro %}

{% macro sonarqube_bronze_window() %}
    b._airbyte_extracted_at BETWEEN (SELECT min(first_at) FROM scope) AND (SELECT max(snapshot_extracted_at) FROM scope)
    AND (
        {{ bronze_tenant('b.insight_tenant_id') }},
        ifNull(b.insight_source_id, ''),
        ifNull(b.project_key, ''),
        ifNull(b.branch, ''),
        b.analysis_id
    ) IN (SELECT insight_tenant_id, insight_source_id, project_key, branch, analysis_id FROM scope)
{% endmacro %}

{% macro sonarqube_read_signature(stamp, kind) %}
    sipHash64(count(), sumWithOverflow(toUnixTimestamp64Milli({{ stamp }})),
        maxIf({{ stamp }}, {{ kind }} = 'complete'))
{% endmacro %}

{% macro sonarqube_snapshot_gaps(target) %}
    WITH changes AS (
        SELECT
            {{ bronze_tenant('b.insight_tenant_id') }} AS insight_tenant_id,
            ifNull(b.insight_source_id, '') AS insight_source_id,
            ifNull(b.project_key, '') AS project_key,
            ifNull(b.branch, '') AS branch,
            b.analysis_id AS analysis_id,
            {{ sonarqube_read_signature('b._airbyte_extracted_at', 'b.record_type') }} AS read_signature,
            min(b._airbyte_extracted_at) AS earliest,
            max(b._airbyte_extracted_at) AS latest
        FROM {{ source('bronze_sonarqube', 'file_snapshots') }} AS b FINAL
        WHERE b.analysis_id != ''
        GROUP BY insight_tenant_id, insight_source_id, project_key, branch, analysis_id
    )

    SELECT
        c.insight_tenant_id AS insight_tenant_id,
        c.insight_source_id AS insight_source_id,
        c.project_key AS project_key,
        c.branch AS branch,
        c.analysis_id AS analysis_id,
        c.earliest AS first_at,
        c.latest AS input_time,
        c.read_signature AS input_version,
        toUInt64(1) AS expected,
        toUInt64(0) AS actual
    FROM changes AS c
    LEFT JOIN {{ target }} AS s FINAL USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
    WHERE s._airbyte_extracted_at IS NULL OR c.latest > s._airbyte_extracted_at
        OR (c.latest = s._airbyte_extracted_at AND c.read_signature != s.read_signature
            AND (s.snapshot_status = 'incomplete' OR c.latest > s.snapshot_extracted_at))
{% endmacro %}

{% macro sonarqube_file_status(lines=none, files=none, rows=none) %}
    {% set grain = 'insight_tenant_id, insight_source_id, project_key, branch, analysis_id' %}
    WITH files AS (
        SELECT
            {{ grain }},
            unique_key,
            _version,
            file_key,
            content_hash,
            line_count,
            _airbyte_extracted_at
        FROM {{ files or ref('sonarqube__files') }} FINAL
        {% if rows %}
        WHERE {{ sonarqube_file_filter(rows) }}
            AND ({{ grain }}) IN ({{ sonarqube_ids(rows) }})
        {% endif %}
    ),
    {% if lines %}
    states AS (
        SELECT
            insight_tenant_id,
            insight_source_id,
            project_key,
            branch,
            file_key,
            content_hash,
            count() AS stored
        FROM {{ lines }} FINAL
        {% if rows %}
        PREWHERE {{ sonarqube_line_filter() }}
        {% endif %}
        GROUP BY insight_tenant_id, insight_source_id, project_key, branch, file_key, content_hash
    ),
    {% endif %}

    totals AS (
        SELECT
            {{ grain }},
            _airbyte_extracted_at AS snapshot_extracted_at,
            max(_version) AS file_version,
            min(unique_key) AS first_key,
            max(unique_key) AS last_key,
            countIf(line_count IS NULL) AS legacy_files,
            sum(line_count) AS declared_lines,
            count() AS file_count
            {% if lines %},
            sum(ifNull(stored, 0)) AS total_lines,
            countIf(line_count IS NOT NULL AND line_count != ifNull(stored, 0)) AS short_files
            {% endif %}
        FROM files
        {% if lines %}
        LEFT JOIN states USING (insight_tenant_id, insight_source_id, project_key, branch, file_key, content_hash)
        {% endif %}
        GROUP BY {{ grain }}, _airbyte_extracted_at
    )

    SELECT
        s.insight_tenant_id AS insight_tenant_id,
        s.insight_source_id AS insight_source_id,
        s.project_key AS project_key,
        s.branch AS branch,
        s.analysis_id AS analysis_id,
        {% if lines %}
        s.first_line_at AS first_at,
        s.expected_lines AS expected,
        ifNull(t.total_lines, 0) AS actual,
        ifNull(t.short_files, 0) = 0 AND actual = expected AS lines_ready,
        {% else %}
        least(s.first_file_at, if(s.expected_lines = 0, s.first_file_at, s.first_line_at)) AS first_at,
        if(file_count_matches, s.expected_lines, s.expected_files) AS expected,
        if(file_count_matches, ifNull(t.declared_lines, 0), ifNull(t.file_count, 0)) AS actual,
        {% endif %}
        s.snapshot_extracted_at AS input_time,
        ifNull(t.file_version, 0) AS input_version,
        ifNull(t.first_key, '') AS first_key,
        ifNull(t.last_key, '') AS last_key,
        ifNull(t.file_count, 0) = s.expected_files AS file_count_matches,
        file_count_matches AND (ifNull(t.legacy_files, 0) > 0 OR ifNull(t.declared_lines, 0) = s.expected_lines) AS files_ready
    FROM {{ ref('sonarqube__snapshots') }} AS s FINAL
    LEFT JOIN totals AS t USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id, snapshot_extracted_at)
    WHERE s.snapshot_status = 'complete'
    {% if rows %}AND ({{ grain }}) IN ({{ sonarqube_ids(rows) }}){% endif %}
{% endmacro %}

{% macro sonarqube_copy_gaps(feeder, target, audit) %}
    {% set grain = 'insight_tenant_id, insight_source_id, project_key, branch, analysis_id' %}
    WITH
    {% for relation in [feeder, target] %}
    {{ 'inputs' if loop.first else 'copies' }} AS (
        SELECT
            {{ grain }},
            {% if loop.first %}
            min(unique_key) AS first_key,
            max(unique_key) AS last_key,
            max(_version) AS latest,
            {% endif %}
            count() AS size,
            groupBitXor(sipHash64(unique_key, _version)) AS digest
        FROM {{ relation }} FINAL
        GROUP BY {{ grain }}
    ){{ ',' if loop.first }}
    {% endfor %}

    SELECT
        {{ grain }},
        ifNull(latest, 0) AS input_version,
        fromUnixTimestamp64Milli(intDiv(input_version, 1000)) AS first_at,
        first_at AS input_time,
        first_key,
        last_key,
        ifNull(i.size, 0) AS expected,
        ifNull(c.size, 0) AS actual
    FROM inputs AS i
    FULL JOIN copies AS c USING ({{ grain }})
    WHERE (expected != actual OR i.digest != c.digest)
    {% if not audit and target.identifier == 'class_quality_files' %}
        AND ({{ grain }}, input_version) IN (
            SELECT {{ grain }}, input_version
            FROM {{ ref('sonarqube__attempts') }} FINAL
            WHERE model_name = 'class_quality_line_coverage' AND phase = 'clear'
        )
    {% endif %}
{% endmacro %}

{% macro sonarqube_line_candidates(target) %}
    {% set grain = 'insight_tenant_id, insight_source_id, project_key, branch, analysis_id' %}
    SELECT *
    FROM ({{ sonarqube_file_status() }})
    WHERE ({{ grain }}, input_time, input_version) NOT IN (
        SELECT {{ grain }}, snapshot_extracted_at, input_version
        FROM {{ ref('sonarqube__attempts') }} FINAL
        WHERE model_name = '{{ target.identifier }}' AND phase = 'clear'
            AND table_id = (SELECT toString(uuid) FROM system.tables WHERE database = '{{ target.schema }}' AND name = '{{ target.identifier }}')
            AND (SELECT total_rows FROM system.tables WHERE database = '{{ target.schema }}' AND name = '{{ target.identifier }}') >= (
                SELECT argMax(table_rows, _version)
                FROM {{ ref('sonarqube__attempts') }} FINAL
                WHERE model_name = '{{ target.identifier }}' AND phase = 'clear'
            )
    )
    {% if target.schema == 'silver' %}
        AND files_ready AND ({{ grain }}, input_time, input_version) IN (
            SELECT {{ grain }}, snapshot_extracted_at, input_version
            FROM {{ ref('sonarqube__attempts') }} FINAL
            WHERE model_name = 'sonarqube__line_coverage' AND phase = 'clear'
        )
    {% else %}
        AND (NOT file_count_matches OR files_ready)
    {% endif %}
{% endmacro %}

{% macro sonarqube_gaps(target, feeder=none, audit=false, final=false) %}
    {% set name = target.identifier %}
    {% if name == 'sonarqube__snapshots' and final %}
        SELECT
            insight_tenant_id, insight_source_id, project_key, branch, analysis_id,
            a.first_at AS first_at,
            a.snapshot_extracted_at AS input_time,
            a.input_version AS input_version
        FROM {{ ref('sonarqube__attempts') }} AS a FINAL
        LEFT JOIN {{ target }} AS s FINAL USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
        WHERE a.model_name = '{{ name }}' AND a.run_id = '{{ invocation_id }}' AND a.phase = 'ended'
            AND (s._airbyte_extracted_at IS NULL OR s._airbyte_extracted_at < a.first_at)
    {% elif name == 'sonarqube__snapshots' %}
        {{ sonarqube_snapshot_gaps(target) }}
    {% elif name == 'sonarqube__files' %}
        SELECT * FROM ({{ sonarqube_file_status(files=target) }})
        WHERE NOT files_ready
    {% elif name in ['sonarqube__line_coverage', 'class_quality_line_coverage'] %}
        {% if audit %}
            SELECT * FROM ({{ sonarqube_file_status(target) }}) WHERE NOT lines_ready
        {% else %}
            {{ sonarqube_line_candidates(target) }}
        {% endif %}
    {% else %}
        {{ sonarqube_copy_gaps(feeder, target, audit) }}
    {% endif %}
{% endmacro %}

{% macro sonarqube_queue(feeder, final=false) %}
    WITH gaps AS (
        SELECT
            insight_tenant_id,
            insight_source_id,
            project_key,
            branch,
            analysis_id,
            first_at,
            input_time,
            {{ 'toUInt64(0)' if this.identifier == 'sonarqube__files' else 'input_version' }} AS input_version,
            {% if this.identifier != 'sonarqube__snapshots' %}
            hex(ifNull(first_key, '')) AS low_key,
            hex(ifNull(last_key, '')) AS high_key,
            {% endif %}
            toUInt8(1) AS missing
        FROM ({{ sonarqube_gaps(this, feeder, final=final) }})
    ),

    previous AS (
        SELECT
            insight_tenant_id,
            insight_source_id,
            project_key,
            branch,
            analysis_id,
            first_at AS recorded_start,
            snapshot_extracted_at AS recorded_end,
            input_version AS recorded_version,
            attempts,
            phase,
            solo
        FROM {{ ref('sonarqube__attempts') }} FINAL
        WHERE model_name = '{{ this.identifier }}'
            {% if not this.identifier.endswith('line_coverage') %}AND phase != 'clear'{% endif %}
            {% if flags.FULL_REFRESH or final %}AND run_id = '{{ invocation_id }}'{% endif %}
    ),

    work AS (
        SELECT
            insight_tenant_id,
            insight_source_id,
            project_key,
            branch,
            analysis_id,
            ifNull(missing, 0) = 0 AS resolved,
            if(resolved, recorded_start, first_at) AS start_time,
            if(resolved, recorded_end, input_time) AS end_time,
            if(resolved, recorded_version, input_version) AS version,
            {% if this.identifier != 'sonarqube__snapshots' %}
            low_key,
            high_key,
            {% endif %}
            ifNull(input_time = recorded_end AND input_version = recorded_version, false) AS same_input,
            resolved {% if final %}OR NOT same_input{% endif %} AS complete,
            ifNull(phase, '') AS prior,
            if(complete, 0, ifNull(attempts, 0) + (same_input AND (prior = 'ended' OR (prior = 'started' AND solo = 1)))) AS failures,
            if(complete OR prior = 'clear', 0, prior = 'started' OR ifNull(solo, 0)) AS isolated
        FROM gaps
        {{ 'LEFT' if this.identifier.endswith('line_coverage') else 'FULL' }} JOIN previous USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
        {% if final %}
        WHERE ifNull(phase, '') = 'ended'
            {% if this.identifier.endswith('line_coverage') %}
            AND input_time = recorded_end AND input_version = recorded_version
            {% endif %}
        {% endif %}
    )

    SELECT
        hex(insight_tenant_id) AS tenant_hex,
        hex(insight_source_id) AS source_hex,
        hex(project_key) AS project_hex,
        hex(branch) AS branch_hex,
        hex(analysis_id) AS analysis_hex,
        toUnixTimestamp64Milli(start_time) AS first_ms,
        toUnixTimestamp64Milli(end_time) AS last_ms,
        version,
        {% if this.identifier != 'sonarqube__snapshots' %}
        low_key,
        high_key,
        {% endif %}
        failures,
        isolated,
        prior,
        complete,
        toJSONString([insight_tenant_id, insight_source_id, project_key, branch, analysis_id]) AS identity_json
    FROM {% if this.schema == 'silver' %}{{ without_removed_instances('work', ['sonarqube']) }}{% else %}work{% endif %}
    ORDER BY (isolated OR failures > 0), failures, start_time, insight_tenant_id, insight_source_id, project_key, branch, analysis_id
{% endmacro %}

{% macro sonarqube_record(rows, phase) %}
    {% for chunk in sonarqube_batches(rows, 100, 'record') %}
        {% set write %}
            INSERT INTO {{ ref('sonarqube__attempts') }}
            SELECT
                item.1,
                item.2,
                concat(item.1, '-', item.2, '-', toJSONString([item.3, item.4, item.5, '{{ this.identifier }}'])),
                fromUnixTimestamp64Milli(toInt64(item.7)),
                {{ 0 if phase == 'clear' else 'item.8' }},
                toUInt64(toUnixTimestamp64Micro(now64(6))),
                item.3,
                item.4,
                item.5,
                '{{ this.identifier }}',
                '{{ phase }}',
                {% if phase == 'started' %}{{ 1 if rows | length == 1 else 0 }}{% else %}item.9{% endif %},
                '{{ invocation_id }}',
                fromUnixTimestamp64Milli(toInt64(item.6)),
                item.10,
                {% if phase == 'clear' and this.identifier.endswith('line_coverage') %}
                (SELECT ifNull(total_rows, 0) FROM system.tables WHERE database = '{{ this.schema }}' AND name = '{{ this.identifier }}'),
                (SELECT toString(uuid) FROM system.tables WHERE database = '{{ this.schema }}' AND name = '{{ this.identifier }}')
                {% else %}
                0,
                ''
                {% endif %}
            FROM (
                SELECT arrayJoin([
                    {% for row in chunk %}
                    ({% for field in row[:5] %}unhex('{{ field }}'), {% endfor %}
                     {{ row.first_ms | int }}, {{ row.last_ms | int }}, {{ row.failures | int }}, {{ row.isolated | int }},
                     {{ row.version | int }}){{ ',' if not loop.last }}
                    {% endfor %}
                ]) AS item
            )
        {% endset %}
        {% do run_query(write) %}
    {% endfor %}
{% endmacro %}

{% macro sonarqube_reconcile(queue) %}
    {% set cleared = [] %}
    {% set failed = [] %}
    {% for row in queue %}
        {% if row.complete %}
            {% do cleared.append(row) %}
        {% elif row.prior in ['started', 'ended'] %}
            {% do failed.append(row) %}
        {% endif %}
    {% endfor %}
    {% do sonarqube_record(cleared, 'clear') %}
    {% do sonarqube_record(failed, 'failed') %}
{% endmacro %}

{% macro sonarqube_insert(rows, settings) %}
    {% do log(this.identifier ~ ' starts a batch. Analyses=' ~ (rows | map(attribute='identity_json') | join(', ')), info=true) %}
    {% do sonarqube_record(rows, 'started') %}
    {% set insert = sql %}
    {% if sonarqube_file_filter() in sql %}
        {% set insert = insert | replace(sonarqube_file_filter(), sonarqube_file_filter(rows)) %}
    {% endif %}
    {% if this.identifier.endswith('line_coverage') %}
        {% set insert = insert | replace(sonarqube_state_filter(), sonarqube_state_filter(true)) %}
    {% endif %}
    {% do run_query('INSERT INTO ' ~ this ~ ' ' ~ insert ~ settings) %}
    {% do sonarqube_record(rows, 'ended') %}
{% endmacro %}

{% macro sonarqube_ids(rows) %}
    {% for row in rows %}
        ({% for field in row[:5] %}unhex('{{ field }}'){{ ', ' if not loop.last }}{% endfor %}){{ ',' if not loop.last }}
    {% endfor %}
{% endmacro %}

{% macro sonarqube_file_filter(rows=none) -%}
    {% if rows -%}
        ({% for row in rows %}
            unique_key BETWEEN unhex('{{ row.low_key }}') AND unhex('{{ row.high_key }}'){{ ' OR' if not loop.last }}
        {% endfor %})
    {%- else -%}
        unique_key = '__sq_empty_batch__'
    {%- endif %}
{%- endmacro %}

{% macro sonarqube_state() -%}
    insight_tenant_id, insight_source_id, project_key, branch, file_key, content_hash
{%- endmacro %}

{% macro sonarqube_state_filter(active=false) -%}
    {% if active -%}
        (line_count IS NULL OR ({{ sonarqube_state() }}, line_count) NOT IN (
            SELECT {{ sonarqube_state() }}, count()
            FROM {{ this }} FINAL
            PREWHERE {{ sonarqube_line_filter() }}
            GROUP BY {{ sonarqube_state() }}
        ))
    {%- else -%}
        toUInt8(0) = 1
    {%- endif %}
{%- endmacro %}

{% macro sonarqube_pending(feeder, settings, final=false) %}
    {% set queue = run_query(sonarqube_queue(feeder, final) ~ settings).rows %}
    {% if not this.identifier.endswith('line_coverage') %}
        {{ return(queue) }}
    {% endif %}
    {% set pending = [] %}
    {% set cleared = [] %}
    {% for rows in sonarqube_batches(queue, 40, 'check') %}
        {% set check %}
            SELECT
                toJSONString([insight_tenant_id, insight_source_id, project_key, branch, analysis_id]) AS identity_json,
                input_version,
                toUnixTimestamp64Milli(input_time) AS last_ms,
                files_ready AND lines_ready AS ready
            FROM ({{ sonarqube_file_status(this, rows=rows) }})
        {% endset %}
        {% set checked = {} %}
        {% for status in run_query(check ~ settings).rows %}
            {% do checked.update({status.identity_json: status}) %}
        {% endfor %}
        {% for row in rows %}
            {% set status = checked.get(row.identity_json) %}
            {% if status and status.input_version == row.version and status.last_ms == row.last_ms %}
                {% do (cleared if status.ready else pending).append(row) %}
            {% endif %}
        {% endfor %}
    {% endfor %}
    {% if not final %}
        {% do sonarqube_record(pending | selectattr('prior', 'equalto', 'clear') | list, 'waiting') %}
    {% endif %}
    {% do sonarqube_record(cleared, 'clear') %}
    {{ return(pending) }}
{% endmacro %}

{% macro sonarqube_batches(rows, limit, kind) %}
    {% set batches = [] %}
    {% set budget = 224 * 1024 %}
    {% set batch = namespace(used=0, start=true) %}
    {% set ranges = kind == 'check' or (kind == 'insert' and sonarqube_file_filter() in sql) %}
    {% set identities = {'check': 2, 'record': 1, 'insert': 0}[kind] %}
    {% for row in rows %}
        {% set isolated = kind == 'insert' and row.isolated %}
        {% set bytes = identities * (row[:5] | join | length) %}
        {% if ranges %}
            {% set bytes = bytes + row.low_key | length + row.high_key | length %}
        {% endif %}
        {% set bytes = bytes + 512 if bytes else 0 %}
        {% if bytes > budget %}
            {{ exceptions.raise_compiler_error(this.identifier ~ ' exceeds the SQL size limit for ' ~ row.identity_json) }}
        {% endif %}
        {% if batch.start or isolated or batch.used + bytes > budget %}
            {% do batches.append([]) %}
            {% set batch.used = 0 %}
        {% endif %}
        {% do batches[-1].append(row) %}
        {% set batch.used = batch.used + bytes %}
        {% set batch.start = isolated or batches[-1] | length == limit %}
    {% endfor %}
    {{ return(batches) }}
{% endmacro %}

{% macro sonarqube_drain(feeder=none) %}
    {% if execute %}
        {% set size = 8192 if this.identifier in ['class_quality_analyses', 'mtr_quality_project_coverage'] else 40 %}
        {% set settings = adapter.get_model_query_settings(model) %}
        {% set queue = sonarqube_pending(feeder, settings) %}
        {% do sonarqube_reconcile(queue) %}
        {% set waiting = queue | rejectattr('complete') | selectattr('failures', 'lt', 3) | list %}
        {% for rows in sonarqube_batches(waiting, size, 'insert') %}
            {% do sonarqube_insert(rows, settings) %}
        {% endfor %}
        {% if waiting %}
            {% do sonarqube_reconcile(sonarqube_pending(feeder, settings, final=true)) %}
        {% endif %}
    {% endif %}
    SELECT 1
{% endmacro %}

{% macro sonarqube_coverage(writers=false) %}
    SELECT
        w.insight_tenant_id AS insight_tenant_id,
        w.insight_source_id AS insight_source_id,
        w.project_key AS project_key,
        w.branch AS branch,
        w.analysis_id AS analysis_id,
        ifNull(b.file_key, '') AS file_key,
        {% if writers %}
        w.analysis_date AS analysis_date,
        w.revision AS revision,
        w.file_path AS file_path,
        w.content_hash AS content_hash,
        w.extracted AS extracted,
        if(w.line_count IS NULL, b.unique_key, NULL) AS legacy_key,
        {% endif %}
        b.line_number AS line_number,
        JSONExtract(b.metadata, 'lineHits', 'Nullable(UInt64)') AS line_hits,
        JSONExtract(b.metadata, 'conditions', 'Nullable(UInt64)') AS conditions,
        JSONExtract(b.metadata, 'coveredConditions', 'Nullable(UInt64)') AS covered_conditions,
        nullIf(JSONExtractString(b.metadata, 'scmRevision'), '') AS scm_revision
    FROM {{ source('bronze_sonarqube', 'file_snapshots') }} AS b FINAL
    INNER JOIN {{ 'writers' if writers else 'scope' }} AS w
        ON {{ bronze_tenant('b.insight_tenant_id') }} = w.insight_tenant_id
        AND ifNull(b.insight_source_id, '') = w.insight_source_id
        AND ifNull(b.project_key, '') = w.project_key
        AND ifNull(b.branch, '') = w.branch
        AND b.analysis_id = w.analysis_id
        {% if writers %}AND ifNull(b.file_key, '') = w.file_key{% endif %}
    PREWHERE {{ sonarqube_bronze_window() }}
    WHERE b.record_type = 'coverage'
        AND b._airbyte_extracted_at BETWEEN w.first_at AND w.{{ 'extracted' if writers else 'snapshot_extracted_at' }}
{% endmacro %}

{% macro sonarqube_hash() %}
    hex(sipHash128(toJSONString(arraySort(groupArray(
        tuple(line_number, line_hits, conditions, covered_conditions, scm_revision)
    )))))
{% endmacro %}

{% macro sonarqube_line_key(number) -%}
    concat(insight_tenant_id, '-', insight_source_id, '-',
        toJSONString([project_key, branch, file_key, content_hash, toString({{ number }})]))
{%- endmacro %}

{% macro sonarqube_batch_files() %}
    SELECT
        f.insight_tenant_id AS insight_tenant_id,
        f.insight_source_id AS insight_source_id,
        f.project_key AS project_key,
        f.branch AS branch,
        f.analysis_id AS analysis_id,
        f.file_key AS file_key,
        f.content_hash AS content_hash,
        f.line_count AS line_count,
        f.analysis_date AS analysis_date,
        f.revision AS revision,
        f.file_path AS file_path,
        w.first_at AS first_at,
        f._airbyte_extracted_at AS extracted
    FROM {{ ref('sonarqube__files') }} AS f FINAL
    INNER JOIN scope AS w USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id)
    WHERE f._airbyte_extracted_at = w.snapshot_extracted_at
        AND f._version = w.input_version
        AND {{ sonarqube_file_filter() }}
{% endmacro %}

{% macro sonarqube_writers() %}
files AS (
    {{ sonarqube_batch_files() }}
),

writers AS (
    SELECT *
    FROM files
    WHERE {{ sonarqube_state_filter() }}
    ORDER BY extracted, analysis_id
    LIMIT 1 BY {{ sonarqube_state() }}
)
{% endmacro %}

{% macro sonarqube_line_filter() %}
    content_hash IN (SELECT content_hash FROM files)
    AND ({{ sonarqube_state() }}) IN (SELECT {{ sonarqube_state() }} FROM files)
{% endmacro %}
