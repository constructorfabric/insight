{{ config(
    materialized='view',
    schema='staging',
    tags=['sonarqube', 'silver:class_quality_line_coverage']
) }}

WITH lines AS (
    SELECT
        {{ bronze_tenant('b.insight_tenant_id') }} AS insight_tenant_id,
        ifNull(b.insight_source_id, '') AS insight_source_id,
        ifNull(b.project_key, '') AS project_key,
        ifNull(b.branch, '') AS branch,
        b.analysis_id AS analysis_id,
        ifNull(b.file_key, '') AS file_key,
        b.unique_key AS unique_key,
        b.line_number AS line_number,
        JSONExtract(b.metadata, 'lineHits', 'Nullable(UInt64)') AS line_hits,
        JSONExtract(b.metadata, 'conditions', 'Nullable(UInt64)') AS conditions,
        JSONExtract(b.metadata, 'coveredConditions', 'Nullable(UInt64)') AS covered_conditions,
        nullIf(JSONExtractString(b.metadata, 'scmRevision'), '') AS scm_revision
    FROM {{ source('bronze_sonarqube', 'file_snapshots') }} AS b FINAL
    WHERE b.record_type = 'coverage' AND b.analysis_id != ''
)

SELECT
    f.insight_tenant_id AS insight_tenant_id,
    f.insight_source_id AS insight_source_id,
    f.project_key AS project_key,
    f.branch AS branch,
    f.analysis_id AS analysis_id,
    l.unique_key,
    f.analysis_date,
    f.revision,
    f.file_key AS file_key,
    f.file_path,
    l.line_number,
    l.line_hits,
    l.conditions,
    l.covered_conditions,
    l.scm_revision
FROM lines AS l
INNER JOIN {{ ref('sonarqube__files') }} AS f FINAL USING (insight_tenant_id, insight_source_id, project_key, branch, analysis_id, file_key)
