# Quality in Silver

The first metric is line coverage. The [Silver models](../../../silver/quality/) use only SonarQube data.

## First questions

| Question | Silver relation | One row represents |
|---|---|---|
| What did the scanner analyse? | `class_quality_analyses` | One analysis with project, branch, UTC time, revision and snapshot status |
| Which files were present? | `class_quality_files` | One file at one complete analysis, including files with no measured lines |
| Which lines did tests miss? | `class_quality_line_coverage` | One line in one file at one complete analysis, with hits and condition counts |
| Which files lack coverage? | `mtr_quality_file_coverage` | One file at one analysis, with SonarQube file measures |
| How much of the project do tests cover? | `mtr_quality_project_coverage` | One project at one analysis, with SonarQube project measures |

Each analysis key includes tenant, source, project, branch and analysis ID. An empty branch identifies a request
without an explicit branch. Keep it separate from a named branch if access to branch details changes.

Read Silver tables with `FINAL`. To select one source, use
`startsWith(unique_key, concat(tenant_uuid, '-', source_id, '-['))` for index pruning.
Also match the tenant and source columns exactly.

## Incremental builds

The first build and a full refresh read all retained data with `FINAL`.
Each class copies batches from one SonarQube staging model with the tag `silver_batch_feeder:<class>`.
The class uses `ref()` to select columns by name. It omits extraction times and adds `_copied_at`.
Compilation rejects a missing feeder, a second feeder or a `silver:<class>` union contributor.
The metrics read the corresponding classes.
Each model leaves out the analyses of an instance that reconcile removed, and records no attempt for them.
The models keep rows without a time limit. A tenant delete removes all Silver rows for that tenant.

Each incremental run copies up to 8192 rows for analyses and project coverage.
The file and line models copy up to 40 whole analyses each. A backlog can require several runs.

Each model compares the latest input version with its own watermark for each analysis.
The model also compares the row counts of individual inserts. It copies an analysis again after a short insert.
A late completion marker can change the status and measures even if the extraction times stay the same.
The staging insert time distinguishes these versions. The Silver insert time distinguishes retries of the same version.

ClickHouse projections store the counts and key ranges for each insert.
The first incremental run on existing staging tables builds these projections once.
The file and line models read the selected key ranges with `FINAL` and check all five parts of the analysis key.
The analysis and project models read the exact keys for the current attempt.

Each model records its attempts in `sonarqube__attempts` before the insert.
After three attempts the model skips that input version so later analyses can proceed.
The post-sync check `assert_sonarqube_silver_copies` reports unresolved copies at this limit.
Correct the cause and run a full refresh to retry them.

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
