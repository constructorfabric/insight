{{ config(
    tags=['data_quality'],
    severity='warn',
    store_failures=true,
    meta={
        'title': 'Every observed status, issue type and resolution value is mapped',
        'domain': 'task-tracking',
        'category': 'coverage',
        'tier': 'error',
        'remediation': 'A status, issue type or resolution value appears in the field history of a task source, but no operator decision covers it. An unmapped issue type or resolution falls to the source default and leaves bugs_fixed, closed_task and the resolution split. An unmapped status never resolves to a lifecycle category. Read the audit relation: each row names the field, the value and the project. Add the row to environments/<env>/clickhouse/field-value-map/ (task-values.tsv for a status, *-types.tsv or *-resolutions.tsv for the others) and redeploy. To keep a value unclassified on purpose, map it to unknown (issue type, resolution) or undefined (status).'
    }
) }}

-- Every value of a field that plays the status, issuetype or resolution role
-- must carry an explicit decision. A source default does not count: it routes
-- every new value to one answer, so a new bug type would read as a task or as
-- unknown and nothing would say so.
--
-- Statuses are checked only where an operator bound the status field: Jira
-- states the category of each status itself and owes no decision.

WITH authored AS (
    SELECT
        insight_tenant_id,
        insight_source_id,
        data_source,
        field_id,
        argMax(role, (valid_from, recorded_at)) AS role
    FROM config.task_field_roles FINAL
    WHERE valid_from <= now64(3)
    GROUP BY insight_tenant_id, insight_source_id, data_source, field_id
    HAVING argMax(is_deleted, (valid_from, recorded_at)) = 0
),

-- INVARIANT: the same built-in Jira roles as gold task_field_roles_current; an
-- authored row for the field, `ignored` included, wins over the built-in one.
-- WORKAROUND: ClickHouse inlines a CTE at each read, and `bound` reads this one
-- four times. A scalar subquery runs once per query, so the history scan runs once.
jira_sources AS (
    SELECT
        source.1 AS insight_tenant_id,
        source.2 AS insight_source_id,
        source.3 AS data_source
    FROM (
        SELECT arrayJoin((
            SELECT groupUniqArray((insight_tenant_id, insight_source_id, data_source))
            FROM silver.class_task_field_history
            WHERE data_source = 'jira'
        )) AS source
    )
),

jira_builtin AS (
    SELECT
        s.insight_tenant_id AS insight_tenant_id,
        s.insight_source_id AS insight_source_id,
        s.data_source       AS data_source,
        s.builtin.1         AS field_id,
        s.builtin.2         AS role
    FROM (
        SELECT insight_tenant_id, insight_source_id, data_source, builtin
        FROM jira_sources
        ARRAY JOIN [('issuetype', 'issuetype'), ('resolution', 'resolution')] AS builtin
    ) AS s
    LEFT ANTI JOIN authored AS a
        ON a.insight_tenant_id = s.insight_tenant_id
        AND a.insight_source_id = s.insight_source_id
        AND a.data_source = s.data_source
        AND a.field_id = s.builtin.1
),

bound AS (
    SELECT insight_tenant_id, insight_source_id, data_source, field_id, role
    FROM authored
    WHERE role IN ('status', 'issuetype', 'resolution')

    UNION ALL

    SELECT insight_tenant_id, insight_source_id, data_source, field_id, role
    FROM jira_builtin
),

-- Statuses are decided in `task_value_map`; issue types and resolutions in
-- `field_value_map`, which names no vendor field, so a decision belongs to
-- whichever field carries the matching role.
mapped AS (
    SELECT DISTINCT
        m.insight_tenant_id AS insight_tenant_id,
        m.insight_source_id AS insight_source_id,
        m.data_source       AS data_source,
        m.field_id          AS field_id,
        m.value_id          AS value_id
    FROM config.task_value_map AS m FINAL
    INNER JOIN bound AS b
        ON b.insight_tenant_id = m.insight_tenant_id
        AND b.insight_source_id = m.insight_source_id
        AND b.data_source = m.data_source
        AND b.field_id = m.field_id
    WHERE m.is_deleted = 0 AND m.valid_from <= now64(3)
      AND b.role = 'status'

    UNION ALL

    -- A status the vendor marks resolved is `done` without a row; only an open
    -- status nobody decided stays `undefined`.
    SELECT DISTINCT
        b.insight_tenant_id AS insight_tenant_id,
        b.insight_source_id AS insight_source_id,
        b.data_source       AS data_source,
        b.field_id          AS field_id,
        st.status_id        AS value_id
    FROM silver.class_task_statuses AS st FINAL
    INNER JOIN bound AS b
        ON b.insight_tenant_id = st.insight_tenant_id
        AND b.insight_source_id = st.insight_source_id
        AND b.data_source = st.data_source
    WHERE b.role = 'status'
      AND st.status_category IN ('new', 'in_progress', 'done')

    UNION ALL

    SELECT DISTINCT
        b.insight_tenant_id AS insight_tenant_id,
        b.insight_source_id AS insight_source_id,
        b.data_source       AS data_source,
        b.field_id          AS field_id,
        m.source_key        AS value_id
    FROM config.field_value_map AS m FINAL
    INNER JOIN bound AS b
        ON b.insight_tenant_id = m.insight_tenant_id
        AND b.insight_source_id = m.insight_source_id
        AND b.data_source = m.data_source
    WHERE m.is_deleted = 0 AND m.valid_from <= now64(3)
      AND ((m.field = 'issue_type' AND b.role = 'issuetype')
           OR (m.field = 'resolution' AND b.role = 'resolution'))
),

observed AS (
    SELECT
        fh.insight_tenant_id                                   AS insight_tenant_id,
        fh.insight_source_id                                   AS insight_source_id,
        fh.data_source                                         AS data_source,
        b.role                                                 AS role,
        fh.field_id                                            AS field_id,
        fh.value_ids[1]                                        AS value_id,
        replaceRegexpOne(fh.id_readable, '[-#][0-9]+$', '')    AS project,
        any(fh.value_displays[1])                              AS value_display,
        uniqExact(fh.issue_id)                                 AS issues
    FROM silver.class_task_field_history AS fh FINAL
    INNER JOIN bound AS b
        ON b.insight_tenant_id = fh.insight_tenant_id
        AND b.insight_source_id = fh.insight_source_id
        AND b.data_source = fh.data_source
        AND b.field_id = fh.field_id
    WHERE fh.delta_action = 'set' AND fh.value_ids[1] != ''
      {% if not var('task_board_bindings_enforced', false) %}
      AND NOT startsWith(fh.field_id, 'project_status:')
      {% endif %}
    GROUP BY insight_tenant_id, insight_source_id, data_source, role, field_id, value_id, project
)

SELECT o.*
FROM observed AS o
LEFT ANTI JOIN mapped AS m
    ON m.insight_tenant_id = o.insight_tenant_id
    AND m.insight_source_id = o.insight_source_id
    AND m.data_source = o.data_source
    AND m.field_id = o.field_id
    AND m.value_id = o.value_id
