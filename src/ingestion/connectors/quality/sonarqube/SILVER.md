# Quality in Silver

The first metric is line coverage. The [Silver models](../../../silver/quality/) use only SonarQube data.

## First questions

| Question | Silver relation | One row represents |
|---|---|---|
| What did the scanner analyse? | `class_quality_analyses` | One analysis with project, branch, UTC time, revision and snapshot status |
| Which files were present? | `class_quality_files` | One file at one complete analysis, including files with no measured lines |
| Which lines did tests miss? | `class_quality_line_coverage` | One line of a file state on a branch, with hits and condition counts |
| Which files lack coverage? | `mtr_quality_file_coverage` | One file at one analysis, with SonarQube file measures |
| How much of the project do tests cover? | `mtr_quality_project_coverage` | One project at one analysis, with SonarQube project measures |

Each analysis key includes tenant, source, project, branch and analysis ID. An empty branch identifies a request
without an explicit branch. Keep it separate from a named branch if access to branch details changes.

Read Silver tables with `FINAL`. To select one source, use
`startsWith(unique_key, concat(tenant_uuid, '-', source_id, '-['))` for index pruning.
Also match the tenant and source columns exactly.

## Read the lines of an analysis

Use the file row for the analysis ID, date and revision.
The line row identifies the first analysis that stored the state. This analysis can change after a full refresh.
Do not filter the line rows by analysis ID. The filter can omit lines.

```sql
SELECT f.file_path, l.line_number, l.line_hits
FROM silver.class_quality_files AS f FINAL
INNER JOIN silver.class_quality_line_coverage AS l FINAL
    USING (insight_tenant_id, insight_source_id, project_key, branch, file_key, content_hash)
WHERE f.insight_tenant_id = '<tenant>' AND f.insight_source_id = '<source>'
    AND f.project_key = '<project>' AND f.branch = '<branch>' AND f.analysis_id = '<analysis>'
```

The same join applies to `staging.sonarqube__files` and `staging.sonarqube__line_coverage`.
The upgrade gives existing rows the hash `analysis:<analysis ID>`. Their file rows have a null `line_count`.
dbt checks the total line count for these analyses. It checks each new file against its own count.

## Incremental builds

Each class copies batches from one SonarQube staging model with the tag `silver_batch_feeder:<class>`.
The class uses `ref()` to select columns by name. It omits extraction times and adds `_copied_at`.
Compilation rejects a missing feeder, a second feeder or a `silver:<class>` union contributor.
The metrics read the corresponding classes.
Each model leaves out the analyses of an instance that reconcile removed, and records no attempt for them.
The models keep rows without a time limit. A tenant delete removes all Silver rows for that tenant.

One run copies all waiting analyses. The first build and a full refresh use the same batches.
Each batch contains up to 8192 analyses for the analysis and project models.
The other models take up to 40 analyses per batch.
Silver copies lines before files. A file row keeps its previous hash until all lines of the analysis are present.

The copy checks compare row counts and a fingerprint of keys and versions for each analysis.
Each copy reads only the input version that dbt selected for its batch.
Silver publishes files only for the version whose line check succeeded.
If another run replaces the input, the next sync checks the new version.

The line model selects one writer per state from its own batch.
An analysis can copy a shared state even if the analysis that wrote it in staging cannot enter Silver.
If the line table UUID changes or its row count decreases, Silver checks the file states again.
It records all pending repairs before it saves the new count. An interruption leaves each unfinished repair in the queue.
A repair writes the whole incomplete state again. Use `FINAL` until the parts merge.

A late completion marker can change the status and measures even if the extraction times stay the same.
The staging insert time distinguishes these versions. The Silver insert time distinguishes retries of the same version.

The [batch rules](README.md#incremental-staging) apply to each Silver model.
The post-sync check `assert_sonarqube_silver_copies` reports missing, extra or outdated copies and the failure count for each analysis and model.
A full refresh clears failures. An interruption can leave only part of the history in Silver.
The next run loads the remaining analyses.

## Coverage rules

Read `line_coverage_pct` directly from SonarQube's `line_coverage` measure at the same scope.
In a synthetic example, the project reports 76.3% and one file reports 82.4%. Store both percentages as supplied.
Keep zero as zero and leave an absent percentage null. Line hits support drill-down only.
The combined `coverage` measure includes conditions and stays in Bronze.

Copy `lines_to_cover` and `uncovered_lines` from the same scope. Derive only `covered_lines` by subtraction.
Leave it null if either count is absent or uncovered lines exceed the total.
The `reported_*` columns retain the original measures for compatibility.

An analysis with no snapshot rows is `missing`. A snapshot with no completion marker or the wrong row count is `incomplete`.
Both states retain the analysis and leave coverage and counts null. Only complete snapshots contribute files and lines.
A time series point without an analysis ID stays separate from analysis results.

## Scope of a future Git specification

Keep the analysis revision and the last change revision of each line when SonarQube supplies them.
The first version needs no Git connection. It does not attribute coverage to authors, pull requests or releases.
A separate specification will cover Bitbucket and GitLab, repository mapping and changed line ranges.

## Later measures

- Use the gate conditions and thresholds recorded at analysis time. Keep missing and failed results distinct.
- Calculate condition coverage from the sums of covered and measured conditions.
- Track new and resolved findings by rule and severity. Keep open issues separate from accepted issues.
- Measure time to review for security hotspots from review events.
- Count duplicated lines once per file even when blocks overlap.
- Keep test totals and duration separate from individual test runs. A link to Allure needs a shared build or run ID.
