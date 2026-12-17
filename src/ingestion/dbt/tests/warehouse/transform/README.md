# Two-tenant warehouse tests

These tests run dbt against a disposable ClickHouse. They empty the bronze tables of every connector and drop the `staging`, `silver`, `identity`, `config` and `insight` databases. Never point them at a shared database.

The tests check that two tenants with the same bronze ids stay apart in the silver unions, the identity layer and every gold family. They compare each relation in `silver`, `identity` and `insight` per tenant. Each relation must have the column `insight_tenant_id`. Each relation must hold rows of the first tenant, except the relations in `UNSEEDED`: the seed writes no bronze for them. The shared harness is `src/ingestion/dbt/tests/two_tenants.py`.

## What the suite does

1. The stand seed generators (`src/ingestion/tools/seed`) write bronze for one tenant. The bronze covers git, CI, CRM, collaboration, AI, AI cost, tasks, wiki and HR.
2. dbt builds the seed's own selection, then every other model that the bronze can feed. The suite then binds each account with an email to a person, as the identity-resolution service does, and builds gold again. The first tenant is built twice, so that the baseline is a settled build.
3. A clone gives the second tenant the same bronze rows with the same source, account and record ids. The config rows of the first tenant are loaded for the second tenant with the key that the operator loader writes. Each tenant gets its own person ids.
4. dbt builds again, first incrementally and then with `--full-refresh`.

The tests then assert:

- The rows of the first tenant are the same before and after the second tenant arrives: no extra row, no lost row, no changed value.
- Each tenant reads the same rows from the same bronze, and each row names only the persons of its own tenant.

A comparison across builds leaves out the columns that the build clock stamps (`BUILD_CLOCK_COLUMNS` in `scenario.py`). A comparison across tenants also leaves out `unique_key`, because models hash the tenant into it.

The real destination creates the bronze tables (`tests/bronze.py`). Put `docker`, mikefarah `yq` v4 and `jq` on `PATH`. CI runs the suite in `.github/workflows/two-tenant-warehouse.yml`.

## Run the suite

```bash
. src/ingestion/scripts/bootstrap-db/pins.env
docker run -d --name two-tenant-warehouse-test -p 18127:8123 \
  -e CLICKHOUSE_USER=insight -e CLICKHOUSE_PASSWORD=insight \
  -e CLICKHOUSE_DB=insight -e CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT=1 \
  "$CLICKHOUSE_SERVER_IMAGE"
python3.12 -m venv /tmp/two-tenant-warehouse-venv
/tmp/two-tenant-warehouse-venv/bin/pip install "dbt-core==$DBT_CORE_VERSION" \
  "dbt-clickhouse==$DBT_CLICKHOUSE_VERSION" \
  -r src/ingestion/dbt/tests/warehouse/transform/requirements.txt
cd src/ingestion/dbt/tests/warehouse/transform
CLICKHOUSE_HOST=127.0.0.1 CLICKHOUSE_PORT=18127 \
CLICKHOUSE_CONTAINER_HOST=host.docker.internal \
CLICKHOUSE_USER=insight CLICKHOUSE_PASSWORD=insight \
TRANSFORM_TEST_DISPOSABLE=yes \
/tmp/two-tenant-warehouse-venv/bin/pytest -q
```

`CLICKHOUSE_CONTAINER_HOST` is the address of the server for the container of the destination: `host.docker.internal` on Docker Desktop, the bridge gateway on Linux.
