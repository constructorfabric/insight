---
status: accepted
date: 2026-12-22
---

# ADR-0012: A Metric Reads Only the Rows of Its Tenant, Outside Bronze and Staging

<!-- toc -->

- [Context and Problem Statement](#context-and-problem-statement)
- [Decision Drivers](#decision-drivers)
- [Considered Options](#considered-options)
- [Decision Outcome](#decision-outcome)
  - [Consequences](#consequences)
  - [Confirmation](#confirmation)
- [Pros and Cons of the Options](#pros-and-cons-of-the-options)
  - [Keep the reader on every database](#keep-the-reader-on-every-database)
  - [Gold and datasets only](#gold-and-datasets-only)
  - [Every database except bronze, staging and system](#every-database-except-bronze-staging-and-system)
- [Traceability](#traceability)

<!-- /toc -->

**ID**: `cpt-insightspec-v3-adr-metric-reads-keep-to-the-tenant`

**Supersedes**: [ADR-0007](./0007-the-query-role-reads-every-database.md) (`cpt-insightspec-v3-adr-the-query-role-reads-every-database`).

## Context and Problem Statement

An installation can hold more than one tenant. A metric is a JSON `MetricQuery`, and the service compiles it to SQL. Before this decision the compiled read ran as a reader with `SELECT` on every database, and no part of it named a tenant. A metric of tenant A could read the rows of tenant B, and a person email could resolve to a person of another tenant.

## Decision Drivers

* A metric returns only the rows of the tenant that runs it, also when two tenants use the same names and identifiers.
* A metric never reads data that is not cleaned.
* Saved metrics and the seeded catalogue read silver tables, and they must keep working.
* One check must not be the only barrier between two tenants.

## Considered Options

* Keep the reader on every database.
* Gold and datasets only.
* Every database except bronze, staging and the system databases, each table cut to the tenant.

## Decision Outcome

Chosen option: every database except bronze, staging and the system databases.

* The compiler refuses a `database` that starts with `bronze`, and `staging`, `system` and `information_schema`, before it builds SQL (`QueryScope::admits`). A dataset is read only by its `dataset` name, which the tenant's own datasets resolve.
* The runner reads the metadata of the one table the metric names. It refuses the table when the table has no `insight_tenant_id` column.
* The compiler reads each relation as `(SELECT * FROM <relation> WHERE insight_tenant_id = '<tenant>')`. This includes the dataset table and the persons of identity that a person field joins.
* The run goes through `Client::scoped`, so the server also filters every relation with `additional_table_filters`.
* The role `insight_v3_ro` gets `SELECT ON *.*` and a partial revoke on `bronze*.*`, `staging.*`, `system.*` and `information_schema.*`. The revoke has a wildcard, so it also closes a bronze database that a connector adds later.

### Consequences

* A table without `insight_tenant_id` cannot be read by a metric. The run answers 400 with the table name.
* A new non-bronze database needs no grant change. The table must carry `insight_tenant_id`.
* Silver tables have `ORDER BY unique_key`. A filter on `insight_tenant_id` does not prune their granules, so a metric over silver reads the whole table.
* A background job (alert checks, nightly scoring) runs for the install tenant until jobs run per tenant.

### Confirmation

* Compiler tests compile the same metric for two tenants and check that each relation is cut to the tenant that runs it.
* Live ClickHouse tests seed two tenants with the same email and the same rows. Each tenant reads only its own rows and its own person.
* Provisioning tests run the role on the pinned ClickHouse version. The reader reads gold, silver and identity, and is refused on bronze, staging and `system.query_log`.

## Pros and Cons of the Options

### Keep the reader on every database

* Good, because no metric breaks.
* Bad, because no part of the read names a tenant.

### Gold and datasets only

* Good, because the grant is smallest.
* Bad, because saved metrics, the seeded catalogue and drilldown record links read silver.

### Every database except bronze, staging and system

* Good, because it meets all drivers.
* Bad, because a metric over silver reads the whole table to find the rows of one tenant.

## Traceability

- **PRD**: [PRD.md](../PRD.md)
- **DESIGN**: [DESIGN.md](../DESIGN.md)
