# Collaboration two-tenant transformation tests

These tests run dbt against a disposable ClickHouse. They empty the collaboration bronze tables and drop the `staging`, `silver`, `identity`, `config` and `insight` databases. Never point them at a shared database.

Each case writes the same source, member, channel, meeting, participant and email ids for two tenants with different values. Then it builds bronze to silver to gold and checks that each tenant reads only its own values. The shared harness is `src/ingestion/dbt/tests/two_tenants.py`.

The real destination creates the bronze tables of M365, Slack, Zoom, Zoom joined meetings, Zulip and BambooHR (`tests/bronze.py`). Put `docker`, mikefarah `yq` v4 and `jq` on `PATH`. CI runs the suite in `.github/workflows/two-tenant-transform.yml`.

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
  -r src/ingestion/dbt/tests/collaboration/transform/requirements.txt
cd src/ingestion/dbt/tests/collaboration/transform
CLICKHOUSE_HOST=127.0.0.1 CLICKHOUSE_PORT=18126 \
CLICKHOUSE_CONTAINER_HOST=host.docker.internal \
CLICKHOUSE_USER=insight CLICKHOUSE_PASSWORD=insight \
TRANSFORM_TEST_DISPOSABLE=yes \
/tmp/two-tenant-dbt-venv/bin/pytest -q
```

`CLICKHOUSE_CONTAINER_HOST` is the address of the server for the container of the destination: `host.docker.internal` on Docker Desktop, the bridge gateway on Linux.
