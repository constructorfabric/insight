# AI two-tenant transformation tests

These tests run dbt against a disposable ClickHouse. They empty the AI bronze tables and drop the `staging`, `silver`, `identity`, `config` and `insight` databases. Never point them at a shared database.

Each case writes the same source, user, account, invoice and email ids for two tenants with different values. Then it builds bronze to silver to gold (`ai_metric_observations`, `ai_cost_metric_observations`) and checks that each tenant reads only its own values. The shared harness is `src/ingestion/dbt/tests/two_tenants.py`. The bronze row writers are in `ai_rows.py`.

- `test_usage.py`: usage of ChatGPT Team, Claude Enterprise, Claude Team and Cursor, the watermark, and the tenant guard.
- `test_lookups.py`: seats, Codex sessions, read references, member envelopes, Cursor event costs and identity inputs of one tenant do not reach the other tenant.
- `test_cost.py`: credit prices, extra usage, invoices and seat prices.

The real destination creates the bronze tables of the five AI connectors (`tests/bronze.py`). Put `docker`, mikefarah `yq` v4 and `jq` on `PATH`. CI runs the suite in `.github/workflows/two-tenant-transform.yml`.

## Run the suite

Start ClickHouse and install dbt as `src/ingestion/dbt/tests/wiki/transform/README.md` shows. Then run:

```bash
cd src/ingestion/dbt/tests/ai/transform
CLICKHOUSE_HOST=127.0.0.1 CLICKHOUSE_PORT=18126 \
CLICKHOUSE_CONTAINER_HOST=host.docker.internal \
CLICKHOUSE_USER=insight CLICKHOUSE_PASSWORD=insight \
TRANSFORM_TEST_DISPOSABLE=yes \
/tmp/two-tenant-dbt-venv/bin/pytest -q
```
