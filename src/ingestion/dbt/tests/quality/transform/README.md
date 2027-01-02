# Quality and dev-portal two-tenant transformation tests

These tests run dbt against a disposable ClickHouse. They empty the Compass, Allure and SonarQube Bronze tables and drop the `staging`, `silver`, `identity`, `config` and `insight` databases. Never point them at a shared database.

Each case writes the same source, project, launch, test case, defect and component ids for two tenants with different values. Then it builds the models and checks that each tenant reads only its own values. The shared harness is `src/ingestion/dbt/tests/two_tenants.py`.

The SonarQube cases check all five Silver models. They use the same source, project, branch and analysis IDs for both tenants.
They also check late completion markers, partial inserts and batches with equal versions.

Compass and Allure stop at staging. No silver, gold or identity model reads `compass__*` or `allure__*`, and no model has a `silver:` tag. The cases check:

- every staging model of Compass (`test_compass.py`) and Allure (`test_allure.py`) per tenant;
- the joins of the Allure test results to the launch environment and the project of the same tenant;
- a launch environment or a project of one tenant that the other tenant does not borrow;
- the watermark of each incremental Allure model, which is per tenant and source;
- a bronze row with a NULL, empty or non-UUID tenant, which fails the build.

The real destination creates the Bronze tables of all three connectors (`tests/bronze.py`). Put `docker`, mikefarah `yq` v4 and `jq` on `PATH`. CI runs the suite in `.github/workflows/two-tenant-transform.yml` as two parallel jobs. A new test file goes to the second job unless the workflow names it for the first.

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
  -r src/ingestion/dbt/tests/quality/transform/requirements.txt
cd src/ingestion/dbt/tests/quality/transform
CLICKHOUSE_HOST=127.0.0.1 CLICKHOUSE_PORT=18126 \
CLICKHOUSE_CONTAINER_HOST=host.docker.internal \
CLICKHOUSE_USER=insight CLICKHOUSE_PASSWORD=insight \
TRANSFORM_TEST_DISPOSABLE=yes \
/tmp/two-tenant-dbt-venv/bin/pytest -q
```

`CLICKHOUSE_CONTAINER_HOST` is the address of the server for the container of the destination: `host.docker.internal` on Docker Desktop, the bridge gateway on Linux.
