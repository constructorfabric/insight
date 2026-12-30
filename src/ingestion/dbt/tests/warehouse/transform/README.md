# Two-tenant warehouse tests

These tests run dbt against a disposable ClickHouse. They empty the bronze tables of every connector and drop the `staging`, `silver`, `identity`, `config` and `insight` databases. Never point them at a shared database.

The tests check that two tenants with the same bronze ids stay apart in the silver unions, the identity layer and every gold family. They compare each relation in `silver`, `identity` and `insight` per tenant. Each relation must have the column `insight_tenant_id`. Each relation must hold rows of the first tenant, except the relations in `UNSEEDED`: the seed writes no bronze for them. The shared harness is `src/ingestion/dbt/tests/two_tenants.py`.

## What the suite does

1. The stand seed generators (`src/ingestion/tools/seed`) write bronze for one tenant. The bronze covers git, CI, CRM, collaboration, AI, AI cost, tasks, wiki and HR. The suite keeps a copy of this bronze.
2. dbt builds the seed's own selection, then every other model that the bronze can feed. The suite then binds each account with an email to a person, as the identity-resolution service does, and builds gold again. Each build of a tenant alone runs twice, so that the baseline is a settled build.
3. The suite empties the warehouse. A clone gives the second tenant the bronze rows with the same source, account and record ids, less about one row in five of each table (`LEFT_OUT_OF_CLONE`). The config rows are loaded with the key that the operator loader writes. dbt builds the second tenant alone.
4. The suite loads the bronze of the first tenant again. dbt builds both tenants, first incrementally and then with `--full-refresh`. Each tenant gets its own person ids.

The tests then assert:

- With both tenants, each tenant has the same rows as when it was built alone: no extra row, no lost row, no changed value. The second tenant has fewer bronze rows, so a join or an `IN` filter without `insight_tenant_id` gives it rows of the first tenant.
- Each row names only the persons of its own tenant.

A comparison across builds leaves out the columns that the build clock stamps (`BUILD_CLOCK_COLUMNS` in `scenario.py` and `ACROSS_BUILDS_IGNORED` in `test_two_tenants.py`).

Every build gets the same dbt var `reference_time` (`REFERENCE_TIME` in `scenario.py`). Gold measures open task status spans, task staleness and the recent git coverage window to this instant, so builds minutes apart give the same values.

The suite creates bronze for each connector in `scripts/bootstrap-db/connectors-config.yaml`, except the connectors in `WITHOUT_SILVER`. The real destination creates the bronze tables (`tests/bronze.py`). When the bronze DDL cache holds a dump for this tree, the suite drops the bronze databases and replays the dump instead (docs/testing/TESTING.md, "Bronze DDL cache"). Put `docker`, mikefarah `yq` v4 and `jq` on `PATH`. CI runs the suite as the `warehouse` entry of `.github/workflows/two-tenant-transform.yml`.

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
