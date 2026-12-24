---
status: accepted
date: 2026-12-24
---

# ADR-0013: One Physical Table per Dataset

<!-- toc -->

- [Context and Problem Statement](#context-and-problem-statement)
- [Decision Drivers](#decision-drivers)
- [Considered Options](#considered-options)
- [Decision Outcome](#decision-outcome)
  - [Consequences](#consequences)
  - [Confirmation](#confirmation)
- [Traceability](#traceability)

<!-- /toc -->

**ID**: `cpt-insightspec-v3-adr-a-table-per-dataset`

**Supersedes**: [ADR-0006](./0006-a-table-per-ingest-stream.md) (`cpt-insightspec-v3-adr-a-table-per-ingest-stream`).

## Context and Problem Statement

ADR-0006 gave each ingest stream its own table, created through `PUT /v1/tables/{table}`, next to a shared `raw_data` table. Its open note expected a `dataset` entity to replace the stream as the object that a caller creates and writes to. That entity now exists. An installation can also hold more than one tenant ([ADR-0012](./0012-metric-reads-keep-to-the-tenant.md)).

## Decision Drivers

* A caller creates and writes to a dataset, not to a table name.
* The rows of a dataset belong to one tenant, and a read keeps to that tenant.
* The table shape stays ours: a caller never sends DDL.

## Considered Options

* Keep ADR-0006: a table per stream, named by the caller.
* One shared table for all datasets, told apart by a column.
* A table per dataset, named by the service. **Chosen.**

## Decision Outcome

* An administrator declares a dataset through `PUT /v1/datasets/{name}`. The MariaDB row in `datasets` keeps its name, its body and the name of its physical table.
* Each dataset is one table in the ClickHouse database `insight_datasets`, named `ds_<name>_<uuidv7>`. The name part is the first 64 characters of the dataset name. The suffix is a UUIDv7 that the service draws for each provisioning.
* Each table has the same five columns: `insight_tenant_id`, `id`, `table_name`, `raw_data` and `received_at`. `insight_tenant_id` is the first column of the table and of its `ORDER BY`.
* `POST /v1/raw-data` and `POST /v1/raw-data/batch` name the dataset. The service stamps the tenant from the session on each insert.
* The shared `raw_data` table and `PUT /v1/tables/{table}` are removed. `analytics migrate` heals dataset tables of the older shape.

### Consequences

* The table count grows with the datasets of all tenants.
* A write to a dataset that is not declared is refused.
* A metric reads a dataset only by its `dataset` name, which resolves to the table of the caller's tenant.

### Confirmation

`provisioning_makes_a_table_of_the_ingest_shape` and `a_name_held_by_a_table_without_the_tenant_is_refused_until_the_migration_heals_it` (`store/dataset_tables/tests.rs`) pin the shape. The live test `records_stay_in_the_tenant_that_sent_them_under_the_same_keys` (`domain/dataset_ingest`) writes records for two tenants.

## Traceability

- **PRD**: [PRD.md](../PRD.md)
- **DESIGN**: [DESIGN.md](../DESIGN.md) (`cpt-insightspec-v3-dbtable-raw-data`)
