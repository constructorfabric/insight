---
status: drafting
date: 2026-12-29
---

# SonarQube connector for Insight

The connector copies SonarQube data into `bronze_sonarqube` in ClickHouse.
Release engineers can inspect the evidence for a quality gate and the coverage of each file at a specific analysis.
After the Bronze sync, dbt stages analyses, files and line hits. It builds [line coverage in Silver](../SILVER.md).

Insight polls SonarQube on a schedule. Each pull reads published results with the existing server configuration.
The connector belongs in `src/ingestion/connectors/quality/sonarqube/`.
The workflow templates live in [the Insight chart](../../../../../../charts/insight/templates/ingestion/).

## 1. Scope and operator workflow

A project coverage percentage cannot identify the lines that tests exercised.
An analyst needs the file path, line number and analysis revision to compare coverage with a release later.

1. Configure the SonarQube URL and a read token for the source.
2. Check which projects, branches and API operations the account can read.
3. Run the Airbyte sync. Inspect the records in ClickHouse and compare them with the same API scope.
4. Repeat the sync after a new analysis. Check that the previous snapshot still identifies its own analysis.

The operator can set `max_requests_per_second` per source. A single sync paces all API calls,
including retries, at that rate. Without a configured limit, the client sends the next request when ready.

The connector reads all projects visible to the account.
It keeps the branch or pull request context where the API supplies it.
Access to a branch does not imply access to pull requests or task history.

### Boundary

- Silver covers line hits and SonarQube file and project measures for each analysis. Gold is outside this scope.
- It stores no source file text. It omits source text from line responses and never calls `/api/sources/raw`.
- It collects no Git diffs and performs no repository joins. Identity resolution and release calculations remain outside this sync.
- It creates no dashboards, per-test records or separate stream for test totals.

## 2. Data in Bronze

An **analysis** is one SonarQube result with its own ID.
A **snapshot** records the data that the connector can read for one analysis while it is current.
A **task** is a server job that processes a report. A successful task can produce a failed quality gate.

The numbers identify data groups. One group can require several API calls.
All paths below use GET under `/api/`. The lists group API calls by the data they supply.

### 1. Projects and files

Read `components/search`, `components/show` and `components/tree`.
Keep the complete project catalogue and project details, including tags and available versions.
Keep the directory structure. Preserve file keys, paths and languages for each accessible scope.
Use the file key for API calls and the path to locate the file in a revision.

### 2. Branches and pull requests

Read `project_branches/list` and `project_pull_requests/list` where available.
Keep branch names and the main branch flag. Keep each pull request key with its source and target branches.
Preserve analysis dates and status when present.
Keep the project key with each record.

### 3. Analysis history

Read `project_analyses/search` for each project and branch from the newest stored analysis date.
Keep the analysis key, date and revision. Preserve project version, CI information and events when present.
The analysis key identifies a run even when two runs share a Git revision.

### 4. Metrics, including test results

Read the metric catalogue from `metrics/search`. Use all available keys.
Preserve the type, domain and name of each metric.

| Scope | API | Values |
|---|---|---|
| Project and branch | `measures/component` | Current and new code |
| File | `measures/component_tree` | Current and new code |
| Project and branch | `measures/search_history` | All available dates |

Request current keys with `metricKeys` and history with `metrics`.
Read files with `qualifiers=FIL`. Split large key lists into batches and read each page of each batch.
Keep the period with each new code value. Keep the date of a historical point even when it lacks a value.
The timestamp of a metric is not an analysis ID.

Test totals use the same reads as other metrics.

| Metric | Meaning |
|---|---|
| `tests` | Test count |
| `test_failures` | Failures |
| `test_errors` | Errors |
| `skipped_tests` | Skipped tests |
| `test_execution_time` | Duration in milliseconds |
| `test_success_density` | Success percentage |

An empty `measures` array supplies no values. Coverage can exist without test totals.

### 5. Line coverage

Read `sources/lines` for every file of each new analysis the connector observes, including unchanged files.
Request file ranges with `key`, `from` and `to` in the same branch context.
Keep each line number with its `lineHits` and `scmRevision` when available.
Preserve `conditions` and `coveredConditions` when present.
Keep the analysis ID and its revision separately from the commit that last changed a line.

Synthetic example for `src/Total.cs` in analysis C at revision `abc1234`.

| Line | API field | Bronze lineHits | scmRevision |
|---|---|---|---|
| 10 | Absent | `NULL` | `def5678` |
| 11 | `lineHits: 0` | `0` | `def5678` |
| 12 | `lineHits: 1` | `1` | `abc1234` |

Line 10 has no coverage measurement. Line 11 has a measurement of zero.

### 6. Issues

Read `issues/search` with `additionalFields=_all` for comments and `issues/changelog` for each issue.
Keep the issue key, rule and location. Preserve severity, status and effort.
Include the assignee and dates when present.
Keep the comments and change history with their issue key. Include resolved issues where available.

### 7. Security Hotspots

Read `hotspots/search` across review states and `hotspots/show` for each hotspot.
Keep its key, rule and category. Preserve the location, review status and resolution.
Keep the review history and comments, including empty lists.

### 8. Quality Gates

Read the project assignment from `qualitygates/get_by_project` and the conditions and thresholds from `qualitygates/show`.
Read `qualitygates/project_status` by `analysisId` once for each new analysis.
Keep the overall result and the condition results that the API returns for that analysis.
Do not apply the current thresholds to earlier results.

### 9. Quality Profiles and rules

Read `qualityprofiles/search` and `qualityprofiles/changelog` for the available profiles and languages.
Keep project associations, profile identifiers and the full available change history.
Wait 24 hours after a complete catalogue read. Retry an incomplete read on the next sync.
Request all fields in `f` from `rules/search` for rule details.
Set `since` on `qualityprofiles/changelog` to the server time at the start of the last complete read.
Request active rules with `qprofile`, `activation=true` and `f=actives`.
Keep the active rules and parameter values per profile separately from the rule defaults.
Include rules that no profile uses.
Split searches above 10,000 rules by repository. Split large groups further by severity, status and type.
Check the total number of distinct rules before you save the catalogue cursor.

### 10. Git blame and duplication

Read `sources/scm` with `grouped=false`.
Keep the complete ordered array in one record per file and analysis.
Each entry identifies the line and gives its author, change date and commit SHA.
Combine ranges of the same file without gaps or overlaps.

Read `duplications/show` per file. Keep every group, its blocks and the response's `files` map together.
Each block uses `_ref` within that response, `from` for its first line and `size` for its length.

### 11. Report processing

Read `ce/component` for the queue and the latest task in `current`. Use these records for diagnostics only.
Read up to 10,000 tasks from `ce/activity`. Log the truncation and write a record if more tasks exist.
The API requires the project Administer permission. Record denied access if the account lacks this permission.

Keep the task ID, type and status. Include the project and submitter when available.
Keep the submission, start and end times. Preserve duration, warnings and error information when present.
Keep `analysisId` when the task supplies it. Do not invent an analysis for a failed task.

An empty queue and an inaccessible history convey different information.

## 3. How a sync preserves evidence

```mermaid
sequenceDiagram
    participant SQ as SonarQube API
    participant AB as Airbyte connector
    participant CH as ClickHouse Bronze
    AB->>SQ: Read catalogues and available history
    SQ-->>AB: Return records and analysis IDs
    AB->>CH: Write catalogues and history
    AB->>SQ: Read the current analysis and all files
    SQ-->>AB: Return line data, blame and duplicate blocks
    AB->>SQ: Check the analysis ID again
    SQ-->>AB: Return the current ID
    alt Same ID and complete data
        AB->>CH: Finish the snapshot for this ID
    else ID changed or read incomplete
        AB->>AB: Leave this snapshot incomplete
    end
```

### Record identity

Every record carries `insight_tenant_id`, `insight_source_id` and `unique_key`.
The key distinguishes the source scope and the identity of the source record.
Project records retain their project key. Branch and pull request records distinguish the two kinds of scope.
A file snapshot also identifies the analysis and file. Line coverage also identifies the line within that file.

Repeat reads of the same record produce one logical record.
A change to an issue retains its source identity and its separate history.
A repeated read of a task must not count it twice when it moves from the queue to history.

### History and failures

- **First sync.** Read all history the API exposes. Read the current file snapshot where available.
- **Projects.** Read the complete project list first. Stop with a limit error above 10,000 projects.
  Save the state after each project, branch and pull request.
- **Findings.** Use the first response date from the server for each scope. Subtract one hour from the previous start time.
  Use the earliest new analysis date if it precedes this time. For a pull request, use its changed `analysisDate`.
  For the first read, sort issues by update time in ascending order. Check the distinct key count against the total.
  If pages shift, make up to three attempts. Keep the previous cursor if the count still differs.
  For incremental reads, sort issues by update time in descending order. Stop before the first older issue. Check all hotspot update times.
  Skip unchanged items in the overlap only after delivery of the changelog or review.
  For HTTP 403 or 404, keep the item key and the delivery cursor. Continue incremental searches from the last successful search.
  Retry pending keys in groups of 50. After three denials, pause only that item for four hours of server time.
- **History.** Resume analyses from the latest analysis date. Keep new IDs at the same time.
  Read metric history from the previous history cursor through the newest analysis date. Use that date for every batch and the next cursor.
  Skip metric history if the cursor covers the latest analysis.
  Set `minSubmittedAt` one hour before the latest task submission. Remove repeated task IDs in that interval.
- **Catalogue.** Skip the catalogue for 24 hours after a complete read. Resume profile changes with `since`.
- **Delivery.** Advance cursors only after record delivery. On a scope error, record the reason and keep its previous cursor. Continue with the other scopes.
  Count failures separately for project details, each branch, each pull request and each listing.
  After three consecutive failures, pause only that scope for four hours of server time.
  Log the project, scope and reason once per skip. Clear the count after a successful read or when the pause ends.
- **Snapshots.** Read every page and file range before you mark a snapshot complete.
- **Missed analysis.** If the API retains analysis B but only exposes lines for C, store B in history without a line snapshot.
- **Concurrent analysis.** If C replaces B during a read, never combine their files or mark B complete.
- **Compute tasks.** Check `ce/component` before and after each snapshot. A queued or active task emits `incomplete` with `analysis_in_progress`.
  Ignore tasks for other branches and pull requests. If a task lacks a branch, defer each branch.
  Log the project, branch and deferral count. Skip that analysis after three deferrals. Keep the read failure count separate.
- **Partitions.** Save state after each project and branch. Remove absent partitions only after complete lists.
- **Retries.** Retry only transport errors and HTTP 429, 500, 502, 503 and 504.
  After retry exhaustion or a storage error, check the analysis again. Stop the stream if the check fails.
- **Data error.** If the analysis stays current, emit one `incomplete` record per failed read. Skip that analysis after three consecutive failures for the same project and branch.
- **Failure count.** Start a new count for each new analysis. Clear the count after a complete read.
  Use a stable key for each attempt number and type. Reuse the key for an unconfirmed error. Log each skip with the project, branch and analysis.
- **Authentication error.** Stop the stream on HTTP 401. Keep earlier checkpoints.
- **Interrupted read.** A retry must recover available records without duplicating them. Preserve earlier complete snapshots.
- **Missing access.** Distinguish an unavailable operation from an empty result. Never report unread history as complete.
  After HTTP 403 or 404 on coverage, blame or duplication data, read the inventory. Save the analysis ID and wait for a new analysis.

### Snapshot index

dbt adds a minmax index on `_airbyte_extracted_at` to the Airbyte-owned `bronze_sonarqube.file_snapshots` table.
Reads remain correct without this index. The next dbt run restores the index after an Airbyte reset.

### Snapshot retention

Insight keeps the snapshot rows of every analysis without a time limit, even after project removal.
Deletion requires a separate change.

In a synthetic project, 2,000 files each have 100 lines, one component, three measures, one blame record and one duplication record.
With three project measures, no directories and one complete marker, each analysis adds 212,004 rows.
One new analysis per hourly sync adds 5,088,096 rows per day.

## 4. How staging and Silver store line coverage

Bronze keeps every analysis in full. Staging and Silver store each state of a file once per branch.
An analyst can still read every line of every complete analysis.
dbt can rebuild staging and Silver from the analyses that Bronze holds in full.

| Term | Meaning |
|---|---|
| Batch | Up to 40 whole analyses that one statement loads |
| Content hash | A 128-bit hash of the lines of one file in one analysis |
| File state | The lines of one file that share one content hash |
| Solo run | A statement that loads one analysis |

### Store each file state once

dbt computes the content hash of each file in a new analysis. The hash covers these fields of every line, in line order:

- the line number;
- `lineHits`, `conditions` and `coveredConditions`;
- `scmRevision`.

An absent value and zero give different hashes.

dbt looks for the same file state in the same tenant, source, project and branch.

- **The state is not stored.** dbt writes all lines of the file.
- **The state is stored.** dbt writes no lines. The file row carries the content hash.
- **The file returns to an older state.** That state is already stored, so dbt writes no lines.
- **Two analyses in one batch have the same new state.** dbt writes the lines once.
- **SonarQube returns different lines for an analysis that is already loaded.** dbt stores the new state and updates the file row of that analysis. Other analyses keep their state.

Merge requests and other branches do not take part in the comparison. The load order does not change the lines that the query below returns.

Synthetic example for three analyses of one branch.

| File | Analysis A | Analysis B | Analysis C |
|---|---|---|---|
| `Login.cs` | State 1, lines stored | State 1, no new lines | State 1, no new lines |
| `Order.cs` | State 1, lines stored | State 2, lines stored | State 2, no new lines |
| `Report.cs` | State 1, lines stored | State 2, lines stored | State 1, no new lines |

### Read the lines of one analysis

`sonarqube__files` and `class_quality_files` keep one row for each file of each complete analysis.
They gain two columns: `content_hash` and `line_count`.
`sonarqube__line_coverage` and `class_quality_line_coverage` gain `content_hash`. Their unique key contains the file state and the line number.

```sql
SELECT f.file_path, l.line_number, l.line_hits
FROM silver.class_quality_files AS f FINAL
INNER JOIN silver.class_quality_line_coverage AS l FINAL
    USING (insight_tenant_id, insight_source_id, project_key, branch, file_key, content_hash)
WHERE f.insight_tenant_id = '<tenant>' AND f.insight_source_id = '<source>'
    AND f.project_key = '<project>' AND f.branch = '<branch>' AND f.analysis_id = '<analysis>'
```

Take the analysis ID, revision and date from `class_quality_files`.
On a line row, these fields identify the analysis that first stored the state. They can differ after a rebuild. A filter on them omits lines.

### Upgrade existing tables

The upgrade adds the columns and does not rewrite rows.
On existing rows, `content_hash` has the default `analysis:<analysis ID>`. The query above therefore reads old and new analyses.

New analyses do not reuse old rows. The first new analysis of each branch stores all its lines once.
`line_count` is `NULL` on existing rows. The checks compare the total line count of such an analysis, as before.
Attempts recorded before the upgrade do not count as failures.

### Load everything that waits

One sync loads every analysis that waits at its start. Each model runs its batches one after another until no batch remains.
An analysis waits until the model stores it, even if the model stores newer analyses first.
A batch never divides an analysis. Analyses without a failed batch go first, then those with the fewest failures. Within each group, the oldest go first.

Silver stores the lines of an analysis before its file rows. Until all lines are present, Silver keeps the previous file rows of that analysis.

The first build and a full refresh use the same batches. After an interruption, the next sync continues with the analyses that still wait.
During a full refresh, Silver holds only the analyses loaded so far.

One statement reads the lines of one batch only. Memory for lines does not depend on the length of the queue.

This rule applies to the snapshot, file and line models in staging, and to the file, line and file coverage models in Silver.
The Silver models with one row per analysis take up to 8192 analyses in a batch.

A sync without waiting analyses writes no rows.

### Isolate a failure

dbt records the start of each batch and, after the insert, its end. A batch without an end record failed or stopped.
Before the next attempt, dbt checks which analyses of that batch are complete.
Complete analyses leave the queue without a failure. The rules below apply to the others.

- **A batch of several analyses fails.** The sync stops with an error. No analysis receives a failure. The next sync loads the other analyses first, then each remaining analysis of that batch in a solo run. An analysis stays in solo runs until it is complete or reaches the limit.
- **A solo run fails or stops.** The sync stops with an error. The analysis receives one failure. The next sync tries it after the analyses with fewer failures.
- **A batch has an end record but rows are absent.** Each incomplete analysis receives one failure and waits for the next sync. The sync continues with the other analyses.
- **An analysis has three failures in one model.** That model skips it.
- **An analysis becomes complete.** dbt clears its failures in that model.

One sync gives an analysis at most one failure in each model.
A failed file state affects each analysis that contains it. Each of them can store it, because no analysis owns a state.
dbt keeps one failure record per analysis and model, so repeated syncs do not add records.

A sync that stops in staging does not update Silver. The next successful sync copies all complete analyses.
The error in the log names the model and the analyses of the failed batch.
After a successful sync, the post-sync tests name each analysis at the limit, with its project, branch and model.

To recover an analysis at the limit, correct the cause. Then run `dbt run --select tag:sonarqube+ --full-refresh`.
The full refresh loads all analyses again from Bronze and clears all failures.

### Check completeness

- **Files.** An analysis has all its files when the number of file rows from its latest complete read equals the number of files in Bronze. This number includes files without lines.
- **Lines.** A file has all its lines when its state holds exactly `line_count` rows.

The post-sync tests report each analysis that fails a check. They compare staging with Bronze, and Silver with staging.
Silver does not load a removed instance, and the tests do not report it.

### Cost

In the synthetic project above, 10 of 2,000 files change between two analyses.
Bronze receives 212,004 rows for the new analysis. Staging and Silver each receive 2,000 file rows and 1,000 line rows.
Without the comparison, each receives 200,000 line rows.
dbt reads the lines of each new analysis from Bronze to compute the hashes. The number of requests to SonarQube does not change.
Each sync also scans the keys of all Bronze snapshot rows once to find new analyses, so the time of a sync without new analyses grows with Bronze.

### Acceptance tests

1. Load 100 analyses in one sync. All 100 are complete in staging and Silver.
2. Load a second analysis with one changed file of three. Only that file adds line rows.
3. Read the second analysis with the query above. The result equals its lines in Bronze for all three files.
4. Change only `lineHits` of one line. The file stores a new state.
5. Return a file to its first state. The file adds no line rows.
6. Load the first analysis again with one different line. The query returns the new line for it and the old line for the second analysis.
7. Use the same project, branch, file and analysis IDs in two sources. Neither source reads the lines of the other.
8. Make one of 11 analyses fail every time. The other 10 reach Silver without a full refresh, including the files they share with it.
9. Let that analysis reach three failures. The next sync succeeds, and the post-sync test names the analysis.
10. Stop dbt before, during and after an insert, then run it again. Repeat this for the second read of an analysis with two changed files. No line is absent or duplicate, and a complete analysis receives no failure.
11. Upgrade tables that hold analyses from before this change. The query reads old and new analyses.
12. Run a full refresh of 100 analyses and stop it after the first batch. The next sync completes it, and the query returns the same lines as before.
13. Load an analysis again with new lines and make its Silver line insert fail. The query returns its previous lines until the insert succeeds.

### Risks

- **A direct filter on the line rows returns part of an analysis.** The column descriptions and `SILVER.md` state the join.
- **A lost line row affects each analysis with that file state.** The post-sync tests find it. A full refresh restores it from Bronze.
- **A repeated read of one analysis that stops midway mixes old and new rows in Bronze.** This risk exists today. The connector reads the current analysis again until the snapshot is complete. An analysis that is no longer current keeps the mixed rows.
- **A repeated read of one analysis can return fewer files.** The rows of the absent files stay in staging and Silver. This risk exists today. SonarQube does not change the files of a finished analysis.
- **An interrupted full refresh leaves part of the analyses in Silver until the next sync.** Accepted because an operator starts a full refresh and one statement over all data does not have a memory limit.
- **One analysis that always fails delays Silver by up to four syncs for one model.** One batch fails, then three solo runs fail. Accepted because the other analyses still load.
  A separate model that retries after Silver limits the delay to one sync, but it adds a model.
- **Bronze continues to grow by a full snapshot for each analysis.** Accepted because Bronze is the only full copy of an earlier analysis.
- **Rejected: comparison in the connector.** It saves more space, but a loss in Bronze damages each analysis that uses the lost lines. Reopen it if Bronze storage reaches its limit.
- **Out of scope:** comparison of file measures, blame and duplication; comparison across branches; deletion of old rows.

## 5. Operational questions

- What polling interval fits the server's load and the maximum acceptable delay for new analyses?
- Which server editions and permissions should operators support?
- Which roles can read authors and free text in Bronze?
