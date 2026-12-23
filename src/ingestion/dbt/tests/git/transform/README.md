# Git two-tenant transformation tests

These tests run dbt against a disposable ClickHouse. They empty the git bronze tables and drop the `staging`, `silver`, `identity`, `config` and `insight` databases. Never point them at a shared database.

Each case writes the same source, repository, commit, pull request, account and email ids for two tenants with different values. Then it builds bronze to silver to gold and checks that each tenant reads only its own values. The shared harness is `src/ingestion/dbt/tests/two_tenants.py`. The shared queries are in `git_rows.py`.

The real destination creates the bronze tables of GitHub, GitHub directory, GitLab and Bitbucket Cloud (`tests/bronze.py`). Put `docker`, mikefarah `yq` v4 and `jq` on `PATH`.

## What the suite covers

- `test_gitlab.py`, `test_bitbucket_cloud.py`, `test_github.py`: commits, file changes and a merged pull request reach `silver.class_git_*` and `insight.git_metric_observations` per tenant.
- The same files: rows of one tenant that are older than the watermark of the other tenant still reach gold.
- The same files: CI runs reach `insight.ci_metric_observations`, and a run matches only a commit of its own tenant.
- Squash results: a merge result is derived (`git_derived_commits`) or supersedes file changes (`git_superseded_file_changes`) only in the tenant of its pull request. Bitbucket reports the result as a 12-character prefix. A fast-forward result, an ambiguous prefix and a request with no linked commit collected mark nothing. The merge results of a repository with many unrelated commits stay in a small memory limit.
- `test_two_connectors.py`: two connectors with the same source, repository and request number each resolve a merge result from their own linked commits.
- `test_merge_result_match.py`: a reported merge hash matches each commit that it is a prefix of, and the join stays in a small memory limit.
- `test_gold_spill_threshold.py`: with the settings of the gold models, an aggregation over a large join does not spill each block to disk.
- Bitbucket: the merge time comes from the merge commit of the same tenant.
- Account emails: an email or a login that one tenant owns does not resolve in the other tenant.
- `test_github_directory.py`: member profiles and identity inputs per tenant.
- The identity inputs of GitLab accounts and GitHub directory members keep one watermark for each tenant and source.

## Run the suite

```bash
. src/ingestion/scripts/bootstrap-db/pins.env
docker run -d --name two-tenant-dbt-test -p 18126:8123 \
  -e CLICKHOUSE_USER=insight -e CLICKHOUSE_PASSWORD=insight \
  -e CLICKHOUSE_DB=insight -e CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT=1 \
  "$CLICKHOUSE_SERVER_IMAGE"
python3.12 -m venv /tmp/two-tenant-dbt-venv
/tmp/two-tenant-dbt-venv/bin/pip install "dbt-core==$DBT_CORE_VERSION" \
  "dbt-clickhouse==$DBT_CLICKHOUSE_VERSION" \
  -r src/ingestion/dbt/tests/git/transform/requirements.txt
cd src/ingestion/dbt/tests/git/transform
CLICKHOUSE_HOST=127.0.0.1 CLICKHOUSE_PORT=18126 \
CLICKHOUSE_CONTAINER_HOST=host.docker.internal \
CLICKHOUSE_USER=insight CLICKHOUSE_PASSWORD=insight \
TRANSFORM_TEST_DISPOSABLE=yes \
/tmp/two-tenant-dbt-venv/bin/pytest -q
```

`CLICKHOUSE_CONTAINER_HOST` is the address of the server for the container of the destination: `host.docker.internal` on Docker Desktop, the bridge gateway on Linux.
