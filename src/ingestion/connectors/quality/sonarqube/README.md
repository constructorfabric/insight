# SonarQube Server

The Airbyte source reads the [SonarQube Web API](https://docs.sonarsource.com/sonarqube-server/extension-guide/web-api).
It writes to `bronze_sonarqube` in ClickHouse. The ingestion workflow then builds [line coverage in Silver](SILVER.md).
The [draft PRD](specs/PRD.md) describes the scope.

## Configuration

Use the [Secret template](../../../secrets/connectors/sonarqube.yaml.example).
Set `sonarqube_url` to the server URL, including any base path. Use HTTPS. Local tests can use HTTP on 127.0.0.1.
Set `sonarqube_token` to a user token with read access. Reconcile supplies `insight_tenant_id` and `insight_source_id`.
Use a separate source ID for each server.

To cap the request rate, add `max_requests_per_second: "5"` to the Secret's `stringData`.
Use a positive whole number as a string. Omit the field to leave the rate uncapped.
At 5 requests per second, the client waits at least 200 ms between request starts.
All streams and retries in one sync share this limit. A slow response or retry delay counts toward the interval.
Idle time does not accumulate extra requests. Separate sync processes have independent limits.

Grant Browse access to the projects in scope. Line data needs See Source Code permission.
Task history requires the project Administer permission. Do not grant this permission only for this connector.
Without this permission, the connector writes an access record for task history.
Branch and pull request access depends on the account and server edition.
The connection check reads one page of projects. It does not certify access to all operations.

The descriptor proposes an hourly schedule. The first image build on main supplies the image reference.
Do not enable the schedule before you check the duration and size of a representative sync.

## Tables

The source uses three streams. Each stream has its own read pattern.
Each row has a tenant, a source, a `unique_key`, a `record_type` and a JSON string in `metadata`.
The key starts with `{insight_tenant_id}-{insight_source_id}-`. The tenant ID is a non-nil UUID in canonical lowercase form.
An ordered JSON array follows the prefix. It keeps project, branch, pull request, analysis,
record type, file, line and any additional record identifiers separate.
The destination uses `append_dedup`. Read the tables with `FINAL` for one logical row per key.

| Table | Contents | Read pattern |
|---|---|---|
| `project_data` | Projects, branches, PRs, analyses, gate results, historical metrics, issues, reviews, profiles and processing tasks | Save history cursors per project and scope. Check updated findings with a one-hour overlap. |
| `file_snapshots` | Project and file measures, directory tree, line coverage, blame and duplicate groups | Save the last complete analysis ID, the failed analysis ID and its failure count per project and branch. |
| `catalogue` | Metric definitions, rules, active settings, profiles and profile changes | Wait 24 hours after a complete read. Resume profile changes from the last complete read. |

A user's login, issue text, rule examples and comments can occur in metadata. Restrict access to Bronze.
The source never requests raw files. It accepts only the specified coverage and revision fields from line responses.
The default branch uses the SCM endpoint. Other branches use the author, date and revision from each branch-specific line.
An empty SCM array also uses these fields. Missing values stay null in the blame array.

The connector requests 15 metrics per batch. It reads DATA metrics individually per file through `measures/component`.
For searches above 10,000 results it requests keys from `issues/list` or `hotspots/list` and reads details in batches.
These internal endpoints depend on the server version. The connector checks the key sets and result counts.
A 403 or 404 on an optional operation produces an access record. An invalid page stops the affected read.
The first issue read starts with the oldest updates. If pages shift, the source makes up to three attempts.
The source saves the first issue cursor only after the distinct issue count matches the search total.
For a denied changelog or hotspot review, the source retries the item by key. Other searches stay incremental.
After three denials, the source waits four hours before it retries that item.
The task history record distinguishes an empty history from a denied request.
The source saves state after each project, branch and pull request. A scope error preserves its previous cursor.
After three consecutive errors, only the affected scope pauses for four hours of server time.
The pause is short because SonarQube keeps only one analysis per day after 24 hours by default.
Each skip logs the project, scope and reason. A successful read or the end of the pause clears the count.
If task history exceeds 10,000 results, the source logs the truncation and writes a task history record.

## Snapshot integrity

A snapshot belongs to one project, branch and analysis ID. The revision can repeat across analyses.
The source checks the task queue before and after it buffers a snapshot in a temporary file.
A queued or active task for the branch defers the snapshot. The source ignores tasks for other branches and pull requests.
A task without a branch can defer any branch. Each deferral logs the project, branch and count.
After three deferrals, the source skips that analysis. Deferrals do not count as read failures.
The source checks the current analysis ID again before it emits any file rows.
An ID change discards the buffer and emits an `incomplete` record. A retry reads the current analysis.
If a data error occurs and the analysis stays current, the source emits one `incomplete` record.
Its metadata contains the reason and the file key for a file error.
The source retries the same analysis on the next sync until three consecutive reads fail.
After the third failure, the source skips that analysis. Each skip logs the project, branch and analysis. Each attempt has a separate failure key.
Each new analysis starts a separate count.
A complete read clears the failed ID and its count.
The source saves state after each project and branch.
HTTP 401 stops the stream. After a retry or storage failure, the source checks the analysis again.
If this check fails, the stream stops. Earlier checkpoints remain available.
An inaccessible file operation emits `unavailable`. The connector can still read the current inventory without an analysis ID.
After HTTP 403 or 404 on coverage, blame or duplication data, the source reads the inventory and waits for the next analysis.
A pull request without an analysis ID also has an inventory in `project_data`.
Use only snapshots with a `complete` record and the matching number of rows for historical coverage.
The `complete` marker contains the analysis date and the record count. The count excludes the marker.
A missing marker means that no full snapshot is available.
Check the latest extraction time of access records. A historical denial can remain after a successful read.

The source retains previous complete snapshots. It does not delete records when a project disappears.
Airbyte state skips unchanged complete snapshots. A reset cannot recover lines from an analysis that is no longer current.
The connector reads 500 lines per range. It limits each response to 32 MiB, each file to two million lines and each buffer to 8 GiB.
Each GET has a 5-second connection timeout and a 30-second read timeout. The client retries transport errors and HTTP 429, 500, 502, 503 and 504 twice at most.

## Incremental staging

dbt adds a minmax index on `_airbyte_extracted_at` to the Airbyte-owned `bronze_sonarqube.file_snapshots` table.
After an Airbyte reset, the next dbt run restores the index. Reads remain correct without the index.

With one active source, the index limits each read to recent data.
If another source has an older watermark, ClickHouse can read more history as the table grows.
This can also occur if a source never completes a snapshot. The batch limit still applies.

The snapshot model checks for new source keys before it uses the earliest stored watermark.
Each incremental run stages up to 40 analyses per model for snapshots, files and coverage.
The snapshot model leaves the watermark before the first analysis outside the batch. Analyses can share extraction times.
The file and coverage models compare each expected count with the largest count from one insert.
Each model reads only the extraction windows of up to 40 incomplete inserts from complete snapshots.
Each model records up to three incremental attempts per snapshot, including attempts that write no rows.
After the third short insert, the post-sync test reports the project, branch, analysis and counts.
Check the Bronze records before a full refresh.

Two limits follow from the fixed batch ([#4561](https://github.com/constructorfabric/insight/issues/4561)):

- One run stages at most 40 analyses across all sources. While more than 40 branch analyses arrive between two runs, the backlog grows.
- The first staging of an analysis counts as one of its three attempts. Three transient failures, such as a memory limit or a killed run, therefore end its retries. Stage it again with `dbt run --select tag:sonarqube --full-refresh`.

For each key, the model keeps the newest row in the batch.
The models append versions to ReplacingMergeTree tables. Use `FINAL` to read one row per key before a merge.

| Model | Contents |
|---|---|
| `sonarqube__snapshots` | One row per project, branch and analysis with snapshot data. A later incomplete attempt preserves a complete snapshot and its project measures. |
| `sonarqube__analyses` | One row per analysis record. New records and new snapshots update this table independently. The status stays `missing` until snapshot rows arrive. |
| `sonarqube__attempts` | Number of file or coverage insert attempts for each snapshot. |
| `sonarqube__files` | Files and file measures from complete snapshots. The marker supplies the date and revision before the analysis record arrives. |
| `sonarqube__line_coverage` | Source lines and coverage measurements for these files. A null hit count means no measurement. |

## Local checks

Run these commands in the connector directory. Keep the Airbyte configuration outside the checkout.

```sh
uv sync --locked --extra dev --python 3.12
uv run --locked --extra dev python -m pytest --cov=source_sonarqube
uv run --locked source-sonarqube spec
uv run --locked source-sonarqube check --config "$CONFIG"
uv run --locked source-sonarqube discover --config "$CONFIG"
uv run --locked source-sonarqube read --config "$CONFIG" --catalog "$CATALOG"
```

With a local ClickHouse profile and both coverage streams loaded, run the models and checks from the [dbt directory](../../../dbt).

```sh
dbt build --select tag:sonarqube+
```

Run the [Silver transform tests](../../../dbt/tests/quality/transform/test_line_coverage.py) on a disposable ClickHouse server.
Follow the [quality suite instructions](../../../dbt/tests/quality/transform/README.md) to install the pinned packages and configure the connection.
