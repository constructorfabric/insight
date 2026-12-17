# Ingestion agent notes

Rules for work under `src/ingestion/`. The root `AGENTS.md` also applies. The hard rules for staging and silver models are in `.cf-studio/config/rules/architecture.md` ("dbt Pipeline Conventions"); where a rule below differs for those models, that file wins.

## dbt query cost — ClickHouse

Before you open a PR with a new or changed model, check its plan with `EXPLAIN` and its cost in `system.query_log` (`memory_usage`, `read_rows`, `read_bytes`). Measure on a large synthetic volume on the compose stand. Numbers from a deployed warehouse never go into the PR (see "Never expose production-derived information" in the root `AGENTS.md`).

### Memory and spilling

- Put the smaller or pre-filtered side on the right of a `JOIN`. ClickHouse builds the hash table from the right side in RAM. The planner can swap the sides from estimated sizes (`query_plan_join_swap_table = 'auto'`), and the estimate can be wrong. Models that set `query_plan_join_swap_table: 'false'` run the join in the written order, so there the order is the plan.
- Fix a heavy query first with pre-aggregation, a filter before the join, or a better join order. External spilling (`grace_hash`, `partial_merge`, `max_bytes_before_external_*`) is the last step, not the fix. When you need it, set it in `query_settings` through `instance_query_settings`. The profile already sets the memory cap and the spill thresholds for the run (`scripts/dbt_profiles.py`, `DBT_QUERY_MEMORY_BYTES`).
- Filter rows before a `GROUP BY` or `ORDER BY` on a high-cardinality column. Use `uniq()` only where an approximate count is acceptable; a metric value shown to users stays `uniqExact()`.

### Scans and indexes

- ClickHouse inlines CTEs: each reference to a CTE scans its tables again. A heavy CTE that two or more places read becomes its own materialized intermediate model.
- No `SELECT *` on a `source()` or `ref()` read, also inside a model: each unneeded column costs disk I/O, decompression and RAM.
- Granule pruning needs a filter on a prefix of the table's `ORDER BY` key, or on its partition key. Do not wrap a key column in a non-monotonic function in `WHERE`. Confirm with `EXPLAIN indexes = 1`.
  - Bronze, staging and silver tables have `ORDER BY unique_key` and no partition. A filter on any other column, `insight_tenant_id` included, prunes no granules. `unique_key` starts with `{insight_tenant_id}-{insight_source_id}-`, so `startsWith(unique_key, …)` is a key-prefix filter.
  - Gold serving tables (`metric_serving_table`) have `ORDER BY (insight_tenant_id, source_key, entity_type, entity_id, measure_key, metric_date, …)` and `PARTITION BY toYYYYMM(metric_date)`. Filter on that order.
- `FINAL` stays on every read of a mutable silver relation (see "dbt layering" in the root `AGENTS.md`). Its cost is a merge over all unmerged parts of the columns you read. A `WHERE` on a non-key column does not make that merge smaller, because ClickHouse applies it after `FINAL`. Read only the columns you need, and use a `unique_key` prefix filter where the model allows it.

### Materialization

- Staging and silver models keep `order_by=['unique_key']` and no `partition_by` (architecture.md, hard rule 2).
- Other tables (gold) set an `order_by` that matches how readers filter them, with `insight_tenant_id` first. A `partition_by` is optional and stays coarse (`toYYYYMM(date)`): fine partitions cause "Too many parts" and break `max_partitions_per_insert_block`.
- A new incremental model on a `ReplacingMergeTree` uses `append`: the engine removes duplicates by `unique_key`, and the reader uses `FINAL`. `delete+insert` on RMT is an anti-pattern (architecture.md). It is not free: dbt-clickhouse runs it as a lightweight `DELETE … WHERE unique_key IN (SELECT …)`, which reads the target table to find the rows and writes a row mask into every part that holds one. The rows leave the disk only at the next merge. Rows hidden by the mask still cost `FINAL` work until then.
- `insert_overwrite` replaces whole partitions, so it applies only to a partitioned model.
- `table` models rebuild in full on each run. Use one where the result is small or must be fully recomputed. A large input that grows only by new rows is an `incremental` model.

### Cluster mode

An install can run on a replicated ClickHouse (`clickhouse.clusterMode`, see `charts/insight/README.md`, "ClickHouse topology", and `docs/operations/CLICKHOUSE-CLUSTER-CONVERSION.md`). Each replica holds all rows; there are no shards and no `Distributed` tables. A model must build the same on both topologies.

- Declare every engine through `insight_engine(...)`, never as a literal. Never write `ON CLUSTER` in a model or a hook: the `Replicated` databases replay the DDL on every replica.
- One replica runs the whole query. Cluster mode adds no RAM or CPU to a model, so the limits above are per node in both topologies.
- Every write of the run is a quorum insert (`insert_quorum = auto`, `insert_quorum_parallel = 0`), and every read uses `select_sequential_consistency = 1` (`scripts/dbt_profiles.py`). An insert returns only after the majority of replicas has the part. Prefer few large inserts to many small ones.
- Every replica gets each inserted part. A `table` rebuild writes the full table again on every replica, so large `table` models cost more here than on a single node.
- Mutations and lightweight deletes wait for every replica (`mutations_sync = 2`, `lightweight_deletes_sync = 2`). A `delete+insert` run is as slow as the slowest replica, and fails while a replica is down. Another reason to use `append` on RMT.
- Do not use the adapter's `distributed_table` or `distributed_incremental` materializations, or `GLOBAL IN` / `GLOBAL JOIN`: they are for sharded clusters. If shards ever come, `GLOBAL` must be used on purpose: without it, a subquery on a `Distributed` table runs on every shard for every shard (N² fan-out); with it, the subquery result goes to every shard and costs RAM there.
- ClickHouse 25.7.5 loses the CTE of `INSERT INTO <replicated> WITH c AS (...) SELECT ... FROM c` unless `parallel_distributed_insert_select = 0`. The profile sets it; do not override it in a model.
- The cluster rig (`tests/cluster-rig/`, `.github/workflows/cluster-mode.yml`) builds the models on two replicas in the merge queue. A model change that is green only on the compose stand is not yet verified for cluster mode.
