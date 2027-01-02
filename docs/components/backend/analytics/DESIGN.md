---
status: proposed
date: 2026-12-23
prd: pending
---

# Technical Design -- Analytics Service

- [ ] `p1` - **ID**: `cpt-insightspec-design-analytics-api`

<!-- toc -->

- [1. Architecture Overview](#1-architecture-overview)
  - [1.1 Architectural Vision](#11-architectural-vision)
  - [1.2 Architecture Drivers](#12-architecture-drivers)
  - [1.3 Architecture Layers](#13-architecture-layers)
- [2. Principles & Constraints](#2-principles--constraints)
  - [2.1 Design Principles](#21-design-principles)
  - [2.2 Constraints](#22-constraints)
- [3. Technical Architecture](#3-technical-architecture)
  - [3.1 Domain Model](#31-domain-model)
  - [3.2 Component Model](#32-component-model)
  - [3.3 API Contracts](#33-api-contracts)
  - [3.4 Internal Dependencies](#34-internal-dependencies)
  - [3.5 External Dependencies](#35-external-dependencies)
  - [3.6 Interactions & Sequences](#36-interactions--sequences)
  - [3.7 Database schemas & tables](#37-database-schemas--tables)
  - [3.8 Deployment Topology](#38-deployment-topology)
- [4. Additional Context](#4-additional-context)
  - [Metric families specified beside this document](#metric-families-specified-beside-this-document)
  - [Known gaps](#known-gaps)
  - [Metric passports](#metric-passports)
- [5. Traceability](#5-traceability)

<!-- /toc -->

## 1. Architecture Overview

### 1.1 Architectural Vision

The Analytics API serves metric readings computed from the gold serving relations in ClickHouse. A metric is a **definition**, not a stored query: it names a source relation, the measures it reads, how they combine (sum, ratio, median, percentile, distinct count, standard deviation) and the dimensions a reader may group or filter by. Built-in definitions are declared in `registry.yaml` beside the code and reconciled into MariaDB by the `migrate` job.

A request names the metrics, the people or the tenant, a period and the views it wants (period value, peer comparison, time series, breakdown, rollup, histogram). The service compiles each view into parameterized ClickHouse SQL over `insight.<family>_metric_observations`, resolving source accounts to canonical people inside the query through `identity.account_assignment` and `identity.person_map`. People are never resolved before the query, so a reading and its peer cohort are always resolved against the same identity state.

Authorization and computation fail differently. Before any ClickHouse work the requested people are checked, in one call, against the set identity says the caller may see, and one invisible id refuses the whole request. Once authorized, a view whose ClickHouse query fails answers in its own slot with a stable error code, and the rest of the response stands; a request that cannot be planned, or a view that exceeds its row limit, fails as a whole.

Around that core the service carries the surfaces that read the same relations or the same definitions: evidence drilldown and its export, metric report preview and export, an AI explanation of one reading, product-usage recording. The API Gateway mounts it at `/api/analytics`; every route is versioned under `/v1/...`.

The same binary runs a second gear, `insight-v3-core` ([ADR-0011](../../../domain/insight-v3/specs/ADR/0011-a-second-gear-in-analytics.md)). It holds the definitions that people author: metrics as `MetricQuery` JSON, widgets, dashboards, folders, tags, pins, datasets with their records, alerts, role scoring and chat. The gear serves its routes under `/v3/v1/...`, and the gateway maps `/api/v3` to that prefix. So the service has two public APIs, `/api/analytics` and `/api/v3`, each with its own OpenAPI document. The [v3 design](../../../domain/insight-v3/specs/DESIGN.md) gives the detail of the gear; this document gives the service.

There is one metric catalogue concept with two kinds of metric. A built-in metric is a definition in `registry.yaml`, the same for every tenant. A v3 metric is authored at run time, belongs to one tenant, and reads the warehouse through the `MetricQuery` compiler. Role scoring reads both kinds; the portal lists v3 personal metrics beside the built-in definitions.

### 1.2 Architecture Drivers

The service has no PRD of its own; the drivers below are the product behaviours it exists to serve. The metric families specified beside this document (see section 4) carry their own PRDs.

#### Functional Drivers

| Driver | Design Response |
|--------|-----------------|
| Dashboards read one metric at person, peer and tenant level over any period | One request carries many metrics and views; the compiler batches period and peer views per source and runs at most four view queries at a time per request, beside one absence query |
| Metric meaning is owned by the server, not the portal | Labels, descriptions, explanations, formats and direction live in the definition and reach the portal through `GET /v1/metric-definitions` |
| A person's several source accounts count as one person | Evidence is keyed by source identity; resolution to the canonical person happens at read time through the identity map |
| A reader may only see people the org chart lets them see | Requested person ids pass the identity visibility gate before any query runs |
| A reading can be traced to the records behind it | Drilldown reads the paired `<family>_metric_evidence` relation with the same resolution |
| Readings leave the product as files | Report and drilldown exports in CSV and XLSX, bounded in rows, bytes and time |

#### NFR Allocation

| NFR | Summary | Allocated To | Design Response | Verification Approach |
|-----|---------|--------------|-----------------|----------------------|
| Query safety | No SQL injection through request values | Metric results compiler, drilldown compiler | Every request value is a bound parameter; keys rendered into SQL are escaped literals; failures log a SQL hash, not the SQL | Compiler unit tests; HTTP live tests |
| Person-level authorization | No reading about a person the caller may not see | Visibility gate | Whole-request refusal on any invisible id; an identity that cannot answer is a server error, never a permit | Gate unit tests; stand API tests |
| Failure isolation | One broken metric cannot take down a dashboard | Metric results handler | A failed ClickHouse query becomes a per-view `error` variant with a stable code, detail only for admins; a relation not built yet becomes a `not_ready` view; planning errors and the per-view row limit still fail the whole request | Failure-mapping unit tests |
| Bounded work | No request can hold unbounded warehouse or memory resources | Metric results, drilldown, reports, SQL explorer, AI | Per-request caps on metrics, people, period, filters and rows; per-query ClickHouse limits; per-process semaphores on exports and explanations | Validation unit tests; configuration defaults |
| Schema drift is visible | A definition whose relation changed reports itself unavailable instead of failing every read | Definition validator | Periodic probe of each source relation and definition; status stored on the definition | Validator unit and live tests |

### 1.3 Architecture Layers

```mermaid
graph TB
    subgraph Portal
        FE[React SPA]
    end

    subgraph Gateway["API Gateway"]
        GW[Session to JWT, routing]
    end

    subgraph AnalyticsAPI["Analytics service"]
        API[REST handlers /v1]
        REG[Definition registry]
        VAL[Definition validator]
        QE[Metric results compiler]
        VIS[Visibility gate]
        DD[Drilldown and reports]
        MCP[MCP server and SQL explorer]
        V3[insight-v3-core gear /v3]
    end

    subgraph Identity["Identity Resolution"]
        IR[visible-persons, profiles, me]
    end

    subgraph Storage
        CH[(ClickHouse<br/>gold observations and evidence<br/>identity map, v3 datasets)]
        MDB[(MariaDB<br/>analytics database, insight_v3 database)]
        RDS[(Redis<br/>v3 alert and scoring queues)]
    end

    FE -->|session| GW
    GW -->|JWT| API
    API --> VIS
    VIS -->|forwarded bearer| IR
    API --> QE
    API --> DD
    GW -->|JWT, /api/v3 to /v3| V3
    QE --> REG
    REG --> MDB
    VAL --> MDB
    VAL -->|probe| CH
    QE -->|parameterized SQL| CH
    DD --> CH
    MCP --> CH
    MCP -->|v3 tools| V3
    V3 -->|scoring reads built-in metrics in process| QE
    V3 --> MDB
    V3 -->|MetricQuery SQL, dataset writes| CH
    V3 --> RDS
    V3 -->|forwarded bearer| IR
```

- [ ] `p1` - **ID**: `cpt-insightspec-tech-analytics-layers`

| Layer | Responsibility | Technology |
|-------|---------------|------------|
| API | Route registration, request parsing, authentication, error envelopes, OpenAPI | Constructor Gears api-gateway host, Axum |
| Domain | Definition registry and validation, metric results compilation, drilldown, reports, SQL gate | Rust, pure functions over request and definition values |
| v3 gear | Authored definitions, datasets, `MetricQuery` compiler, alerts, scoring, chat | Rust module `src/v3` of the analytics crate, run as the gear `insight-v3-core` |
| Infrastructure | MariaDB access, ClickHouse client and query execution, identity client, Anthropic client, BullMQ queues | SeaORM, insight-clickhouse, insight-identity, reqwest, Redis |
| Authentication | JWT verification and claim mapping per request | oidc-authn-plugin, single-tenant tenant resolver |

## 2. Principles & Constraints

### 2.1 Design Principles

#### Definitions, Not Raw Tables

- [ ] `p1` - **ID**: `cpt-insightspec-principle-analytics-views`

The portal never names a ClickHouse relation. It asks for metric keys; the definition decides which relation, which measures and which aggregation answer. A built-in definition is data in `registry.yaml`, reconciled on every `migrate`; a definition removed from the registry is disabled, not deleted.

**Why**: The meaning of a number is owned in one place. A relation can be rebuilt or renamed without a portal release, and the validator reports a definition the relation no longer serves.

#### Authorization Is Whole-Request, Computation Is Per-View

- [ ] `p1` - **ID**: `cpt-insightspec-principle-analytics-security-filters`

Requested person ids are checked against identity's answer to "which of these may this caller see" before any warehouse work. One id outside the answer refuses the whole request with 403; a partial response would be indistinguishable from absent data. Reaching identity is required: an unconfigured or failing identity service is a server error, never a permit. On readings and drilldown, callers authenticated as `service` subjects bypass the gate; reports have no bypass.

Once authorized, a ClickHouse failure while computing one view answers 200 with a `view: "error"` variant in that slot, carrying a stable code. A source relation the warehouse has not built yet is not a failure: the view answers `view: "not_ready"` with reason `SOURCE_RELATION_MISSING`, and drilldown and report previews carry the same marker beside empty rows. A relation whose columns disagree with the code still fails. A request that cannot be planned, or a view over its row limit, is refused as a whole. The message carries the underlying description only when identity confirms the caller holds the admin role; an identity that cannot answer the role check degrades the message to generic text and never turns a partial answer into a server error.

**Why**: Permission must never leak through a partial answer, and one broken metric must never blank a dashboard.

#### The Portal Speaks Canonical Person Ids

- [ ] `p1` - **ID**: `cpt-insightspec-principle-analytics-person-ids`

The portal sends canonical person UUIDs. Source accounts, e-mail addresses and logins stay inside the warehouse: managed evidence is keyed by source identity and resolved to the person in the same query that reads it, first through account assignments where a source carries account ids, then through the e-mail map. An account assigned to the reserved excluded person resolves to nobody. Tenant-level reads are taken as already canonical. A person id that is not a UUID is a 400.

**Why**: One key across every route, and a reading and its peer cohort resolved against the same identity state.

#### Peer Statistics Need a Pool

- [ ] `p1` - **ID**: `cpt-insightspec-principle-analytics-peer-floor`

A peer view compares a person against the cohort `insight.metric_entity_cohorts_current` assigns them: their department under the `org_chart` visibility policy, the whole tenant under `flat`. A peer view on a definition without a cohort key is a 400. Its median, quartiles and range are withheld until at least five cohort members have data.

**Why**: Peer aggregates cover people the caller is not individually authorized to see; a minimum pool keeps one person's value from being read back out of a statistic.

### 2.2 Constraints

#### The Server Never Migrates Itself

- [ ] `p1` - **ID**: `cpt-insightspec-constraint-analytics-migrate-job`

Schema changes and built-in definition reconciliation run only in the `migrate` subcommand, which Helm runs as a pre-install and pre-upgrade hook under a MariaDB advisory lock. The server refuses to start when the migration ledger is behind the build, and refuses to start when a CHECK constraint the definition tables rely on is missing.

#### Warehouse Writes Are Limited to Usage Events and Datasets

- [ ] `p1` - **ID**: `cpt-insightspec-constraint-analytics-warehouse-writes`

The service reads the gold, silver and identity relations and writes nothing there. The analytics gear writes only product-usage beacons into `product_usage.usage_events`, using ClickHouse asynchronous inserts; a failed write is logged and the beacon dropped, and with usage recording off the route answers 204 and records nothing. The v3 gear writes only the dataset tables in `insight_datasets`, one table for each dataset. It stamps each record with the tenant of the session, never with a tenant from the request body.

#### Feature Flags Are Per Tenant

- [ ] `p2` - **ID**: `cpt-insightspec-constraint-analytics-tenant-settings`

Three flags apply per tenant: `metricCatalog.tenantMetricsEnabled`, `aiAssist.enabled` and `aiAssist.adminOnly`. The install value is the default. The chart value `tenants[].settings` overrides it for one tenant. The service gets the overrides as `tenant_settings`, a JSON map keyed by tenant UUID, and resolves the flags for the tenant of the caller. The AI model and the AI keys apply to the whole install. When the install or one tenant turns AI assist on, the service does not start without the encryption key.

#### Tenant Comes From the Signed Token

- [ ] `p1` - **ID**: `cpt-insightspec-constraint-analytics-tenant-claim`

The tenant is the signed `tenant_id` claim of the gateway JWT, resolved by the single-tenant resolver; there is no tenant header. Every read of readings, drilldown, reports, absences, usage and person names goes through `insight_clickhouse::Client::scoped` with the caller's `SecurityContext`. The server then filters each relation the statement reads, in joins, CTEs and subqueries too, to the session tenant (`additional_table_filters`). A relation without the tenant column fails the read. There is no switch to turn it off. The SQL explorer is not filtered by tenant.

The v3 gear takes the tenant from the same `SecurityContext`, and from the token on the MCP server. Its rules ([ADR-0012](../../../domain/insight-v3/specs/ADR/0012-metric-reads-keep-to-the-tenant.md)):

- Every v3 table in MariaDB starts with `insight_tenant_id`, and every key and statement names the tenant.
- The `MetricQuery` compiler builds all SQL and adds `insight_tenant_id = ?` to each table it reads. The run then goes through `Client::scoped`, as a second layer.
- A metric reads any database except `bronze*`, `staging`, `system` and `information_schema`; a table without `insight_tenant_id` is refused. The ClickHouse role of the v3 reader has the same limits.
- Jobs, queues and caches are kept per tenant. Each write emits an audit event.

## 3. Technical Architecture

### 3.1 Domain Model

**Technology**: Rust structs, YAML registry, MariaDB rows

**Location**: [registry.yaml](../../../../src/backend/services/analytics/src/domain/metric_definitions/registry.yaml), [builtin.rs](../../../../src/backend/services/analytics/src/domain/metric_definitions/builtin.rs), [metric results DTOs](../../../../src/backend/services/analytics/src/domain/metric_results/dto.rs)

**Core Entities**:

| Entity | Description | Schema |
|--------|-------------|--------|
| Source | A serving relation pair: observations for readings, evidence for drilldown. Each source names a gold relation | [builtin.rs](../../../../src/backend/services/analytics/src/domain/metric_definitions/builtin.rs) |
| Measure | One `measure_key` a source emits, with its evidence granularity, alias collapse and evidence presentation | [builtin.rs](../../../../src/backend/services/analytics/src/domain/metric_definitions/builtin.rs) |
| Definition | A metric: key, label and explanation, format, direction, entity type, computation, optional value transform, optional peer cohort key | [definition.rs](../../../../src/backend/services/analytics/src/domain/metric_definitions/definition.rs) |
| Input | The role a measure plays in a definition: value, numerator or denominator | [builtin.rs](../../../../src/backend/services/analytics/src/domain/metric_definitions/builtin.rs) |
| Metric results request | Entity (people or tenant), period, optional comparison period, metrics with filters and views | [dto.rs](../../../../src/backend/services/analytics/src/domain/metric_results/dto.rs) |
| View result | One view's rows, or an error variant with a stable code | [dto.rs](../../../../src/backend/services/analytics/src/domain/metric_results/dto.rs) |

**Relationships**:

- Source → Measure: a source emits many measures; a measure belongs to one source.
- Definition → Input → Measure: a definition reads one measure (value) or two (numerator and denominator).
- Definition → Dimension: the dimensions a reader may filter or group by, a subset of the source's dimensions.
- Definition → Tag: free tags returned with the listing.
- A key has one built-in definition. Every tenant reads the same catalogue. Tenant-owned metrics are v3 personal metrics, which `insight-v3-core` stores.

Direction (`higher_is_better`, `lower_is_better`, `neutral`) is descriptive: it is returned with every reading and used in no computation.

### 3.2 Component Model

#### Definition Registry

- [ ] `p1` - **ID**: `cpt-insightspec-component-analytics-view-registry`

##### Why this component exists

Every reading starts from a definition. The definitions come from the built-in registry that ships with the code.

##### Responsibility scope

Embed `registry.yaml` at build time and reconcile it into the definition tables on `migrate`: upsert sources, measures and dimensions; replace each definition with its inputs, dimensions and tags in one transaction; disable built-in rows the registry no longer lists. Resolve the built-in definitions a request names; refuse a key with no usable row. A row is usable when it is enabled, its schema status is `ok` or `unchecked`, and its source and measures are enabled and not in error. Serve the full listing to the portal. Render the metric passports document from the registry.

##### Responsibility boundaries

Does not execute readings. Does not decide authorization. Does not probe managed relations (Definition Validator).

##### Related components (by ID)

- `cpt-insightspec-component-analytics-query-engine` -- called by: resolves the definitions a request names
- `cpt-insightspec-component-analytics-definition-validator` -- shares model with: the validator writes the status the registry reads

#### Definition Validator

- [ ] `p1` - **ID**: `cpt-insightspec-component-analytics-definition-validator`

##### Why this component exists

A gold relation can change shape after a definition was written. Without a probe every read of such a definition fails at query time.

##### Responsibility scope

At boot, and every five minutes unless periodic validation is turned off, probe each managed source's observation and evidence relations, the cohort relation and the identity map; probe each definition's measures over the whole relation and its dimension coverage over the 35 days up to the newest row; store the source, evidence and definition status with an error code, the oldest observed date and a monotonic newest observed date.

##### Responsibility boundaries

A probe that cannot run leaves the stored status unchanged.

##### Related components (by ID)

- `cpt-insightspec-component-analytics-view-registry` -- owns data for: definition and source status

#### Metric Results Compiler

- [ ] `p1` - **ID**: `cpt-insightspec-component-analytics-query-engine`

##### Why this component exists

Turns a validated request into the ClickHouse queries that answer it.

##### Responsibility scope

Validate request bounds. Plan queries, batching period and peer views per source and filter set. Compile each view into parameterized SQL over the source's observation relation, with person resolution, dimension filters, value transforms, peer cohorts and the five-member peer floor. Execute rankings first, then the remaining views four at a time; answer a missing source relation with a `not_ready` view and map every other ClickHouse failure to a per-view error code; attach person absences from `silver.class_person_absences` on a best-effort basis.

##### Responsibility boundaries

Does not authorize people (Visibility Gate). Does not read definitions from storage directly (Definition Registry).

##### Related components (by ID)

- `cpt-insightspec-component-analytics-view-registry` -- depends on: definitions
- `cpt-insightspec-component-analytics-visibility-gate` -- depends on: authorization before execution

#### Visibility Gate

- [ ] `p1` - **ID**: `cpt-insightspec-component-analytics-visibility-gate`

##### Why this component exists

Every person-keyed read must be limited to the people the caller may see, and that answer belongs to identity.

##### Responsibility scope

Ask identity which requested people the caller may see (`POST /v1/visible-persons` for readings and drilldown, `POST /v1/profiles/batch` for reports), refuse the request on any miss, refuse tenant-level reads while tenant metrics are disabled, and answer whether a caller is an admin through `GET /v1/me`.

##### Responsibility boundaries

Holds no visibility rules of its own; never caches an answer.

##### Related components (by ID)

- `cpt-insightspec-component-analytics-query-engine` -- called by: authorization before any query
- `cpt-insightspec-component-analytics-evidence-and-reports` -- called by: authorization before any query

#### Evidence and Reports

- [ ] `p2` - **ID**: `cpt-insightspec-component-analytics-evidence-and-reports`

##### Why this component exists

A reading must be traceable to its records, and readings must leave the product as files.

##### Responsibility scope

Drilldown authorizes the requested people first, then pages through `insight.<family>_metric_evidence` with the same person resolution, pinned to the relation snapshot it started on; it requires the definition and its evidence to be `ok`. A ratio pages its source records when both measures declare a `ref` column; otherwise it pages days. A summed denominator shows each record's numerator and denominator; a distinct-count denominator shows instead how many records share the record's day ("Commits that day"), so the reading is the rows divided by their distinct dates. A measure whose presentation names `record_parts` splits a record across rows by that dimension (a commit's lines by file extension); drilldown folds those rows into one, names the three largest parts and totals five or more as "N other types", and keeps only the dimensions every part shares. Report preview and export run the time-series compiler over many people and metrics. Exports write CSV or XLSX off the async runtime, under row, byte, time and concurrency bounds.

A ratio that pages its records with a summed denominator can open on its counted records, those with a numerator other than 0. Its numerator measure declares this with `counted_by_default`. The request field `records` selects `counted` or `all`, and the response selection states the effective choice. The filter is in the query, so the search, the order, the cursor and the export read the same records. A metric without that declaration refuses the field.

##### Responsibility boundaries

Does not define metrics; reads the same definitions as the compiler.

##### Related components (by ID)

- `cpt-insightspec-component-analytics-query-engine` -- shares model with: definitions and the time-series compiler

#### SQL Explorer

- [ ] `p2` - **ID**: `cpt-insightspec-component-analytics-sql-surfaces`

##### Why this component exists

Analysts read the warehouse directly, through an MCP tool or a token-protected HTTP endpoint.

##### Responsibility scope

Run the SQL explorer on its own listener with its own ClickHouse user, gating each statement and bounding SQL size, result size and fetch time.

##### Responsibility boundaries

Does not apply a tenant row filter to the SQL it runs.

#### AI Explanation

- [ ] `p3` - **ID**: `cpt-insightspec-component-analytics-ai-explain`

##### Why this component exists

A reader can ask for a plain-language explanation of one reading.

##### Responsibility scope

Build a prompt from the reading the client sends, the tenant's system prompt and its context entries; call the Anthropic API with a stand-wide key or the caller's own key, sealed at rest with AES-256-GCM; bound in-flight calls and output length. Call the model for the v3 chat: the chat of the insight-v3-core gear sends each Messages request to the host trait `AiModel`, and analytics adds the deployment key `ai_assist.api_key` and the model `ai_assist.model`. The chat uses only the deployment key, never a personal key. Explanation and chat share one Anthropic client and one cap on calls in flight (`ai_calls`).

##### Responsibility boundaries

Does not read the warehouse. Every route but its configuration answers 404 when the feature is off for the tenant of the caller (`cpt-insightspec-constraint-analytics-tenant-settings`). The same per-tenant switch applies to the v3 chat: a chat call of a tenant with AI off does not reach the model, and `/v3/v1/chat` answers 404. A chat call with no deployment key does not reach the model. A call with no free slot answers 429.

##### Related components (by ID)

- `cpt-insightspec-component-analytics-visibility-gate` -- depends on: the admin check for tenant-wide settings

#### insight-v3-core Gear

- [ ] `p1` - **ID**: `cpt-insightspec-component-analytics-v3-gear`

##### Why this component exists

People author their own metrics, widgets and dashboards, load their own datasets, and set alerts and role scoring. The built-in catalogue cannot hold these, because they belong to one tenant and change at run time.

##### Responsibility scope

Store the authored definitions in the MariaDB database `insight_v3`. Accept dataset records, single or in batches, into the tables of `insight_datasets`. Compile `MetricQuery` JSON into tenant-filtered ClickHouse SQL and run metrics, widgets and drilldowns. Schedule alert checks and deliveries, and the nightly scoring run, on BullMQ queues in Redis. Score roles from v3 metrics and from built-in metrics, which it reads in process from the metric results compiler. Give its authoring tools to the MCP server. Answer chat requests; the model call goes through the host trait `AiModel` to the AI component of analytics (`cpt-insightspec-component-analytics-ai-explain`).

##### Responsibility boundaries

Does not change the built-in catalogue. Is off when its configuration section is absent or `enabled` is false; the analytics gear then behaves as if the v3 gear did not exist. The [v3 design](../../../domain/insight-v3/specs/DESIGN.md) gives its tables and rules.

##### Related components (by ID)

- `cpt-insightspec-component-analytics-query-engine` -- depends on: built-in metric readings for scoring
- `cpt-insightspec-component-analytics-sql-surfaces` -- called by: the MCP server publishes the v3 tools
- `cpt-insightspec-component-analytics-visibility-gate` -- shares model with: identity answers who the caller is and whom they may see

#### Operational Reads

- [ ] `p3` - **ID**: `cpt-insightspec-component-analytics-operational-reads`

##### Why this component exists

Admins need to see how the product is used, whether connectors sync and what users report.

##### Responsibility scope

Record usage beacons and serve admin summaries over `product_usage.usage_events`; store feedback and list it for admins.

##### Responsibility boundaries

Every read but the usage configuration is admin-only; nothing here feeds metric readings.

##### Related components (by ID)

- `cpt-insightspec-component-analytics-visibility-gate` -- depends on: the admin check

### 3.3 API Contracts

- [ ] `p1` - **ID**: `cpt-insightspec-interface-analytics-views`

- **Technology**: REST/JSON, RFC 9457 problem details
- **Location**: [openapi.json](openapi.json) for `/api/analytics` and [openapi-v3.json](openapi-v3.json) for `/api/v3`. The commands `analytics openapi` and `analytics openapi-v3` print them from the route tables, and a test fails in CI when a committed document is stale. Where a table below and a contract disagree, the contract is right.
- **Auth**: every route requires an authenticated caller; "admin" marks routes that also require the admin role

One service has two public APIs, and each API has one document. The gateway forwards `/api/analytics/...` with the prefix removed and `/api/v3/...` with the prefix changed to `/v3`. The two route tables do not collide.

**Endpoints Overview** (`/api/analytics`):

| Method | Path | Description | Auth |
|--------|------|-------------|------|
| `POST` | `/v1/metric-results` | Compute readings for people or the tenant | authenticated |
| `GET` | `/v1/metric-definitions` | List every definition the tenant can read | authenticated |
| `POST` | `/v1/metric-drilldown` | Page the evidence behind a reading | authenticated |
| `POST` | `/v1/metric-drilldown/export` | Export that evidence | authenticated |
| `POST` | `/v1/reports/preview`, `/v1/reports/export` | Preview or export a metric report | authenticated |
| `GET` | `/v1/ai/config` | Whether AI explanation is on | authenticated |
| `GET`, `PUT`, `DELETE` | `/v1/ai/credentials` | The caller's own Anthropic key | authenticated |
| `GET`, `PUT`, `DELETE` | `/v1/ai/settings` | The tenant's system prompt | read authenticated; write admin |
| `GET`, `POST` | `/v1/ai/context` | List or add context entries an explanation reads | authenticated; tenant-wide entries admin |
| `PATCH`, `DELETE` | `/v1/ai/context/{id}` | Edit or remove a context entry | authenticated; tenant-wide entries admin |
| `POST` | `/v1/ai/explain` | Explain one reading | admin unless opened to all |
| `POST` | `/v1/usage/events` | Record usage beacons | authenticated |
| `GET` | `/v1/usage/config` | Whether usage is recorded | authenticated |
| `GET` | `/v1/usage/summary`, `/people`, `/pages`, `/actions` | Usage read model | admin |
| `POST`, `GET` | `/v1/feedback` | Send feedback; list it | send authenticated; list admin |

**Endpoints Overview** (`/api/v3`, by area; [openapi-v3.json](openapi-v3.json) lists each route):

| Area | Paths | Auth |
|------|-------|------|
| Definitions | `/v1/metrics`, `/v1/widgets`, `/v1/dashboards` and their `dependents`, `duplicate`, `run`, `drilldown` | authenticated; writes need the right on the object |
| Sharing and order | `/v1/folders`, `/v1/tags`, `/v1/pins`, the `grants` and `transfer` routes, `/v1/orphaned-dashboards`, `/v1/orphaned-folders` | authenticated; owner or admin for grants and transfer |
| Data | `/v1/datasets`, `/v1/raw-data`, `/v1/raw-data/batch`, `/v1/tables` | admin; a personal API token also needs the scope `v3:data-write` to write records |
| Personal metrics | `/v1/personal-metrics`, `/v1/personal-metrics/values`, `/v1/personal-metrics/{id}/records` | authenticated |
| Alerts | `/v1/alerts`, `/v1/alert-destinations` | admin |
| Scoring | `/v1/scoring`, `/v1/scoring/config`, `/v1/scoring/runs` | read authenticated; write admin |
| Chat | `/v1/chat` | admin |

The SQL explorer listens separately, on the MCP port. One MCP server there serves the tool `query_sql` at `/mcp` and the tools of the insight-v3-core gear at `/mcp/v3`. A token reaches a path only when its audience names that path, and it lists and calls only the tools its scopes allow: `query_sql` needs `mcp:query`, and the v3 tools need `mcp:author`. The server mounts a path only when a tool set serves it. The same port serves an HTTP query endpoint authenticated by a static bearer token.

**Error responses** (the contract lists every status per route): 400 for a malformed request, an unknown or unavailable metric key, or a view over its row limit; 401 without a valid token; 403 for an invisible person, a missing admin role, or a tenant-level read while tenant metrics are off; 404 for AI routes, and for the v3 chat, while the feature is off; 415 for a body that is not JSON; 429 when export, drilldown, explanation or chat capacity is exhausted; 500 when identity cannot answer an authorization question.

**Audit events**: a successful write to `/v1/ai/settings` or to a tenant-scope entry of `/v1/ai/context` emits one event to the Redpanda topic `insight.audit.events` through the shared crate `insight-audit`. A refused or failed write emits nothing. The tenant, the actor and the view-as impersonator come from the caller's `SecurityContext`, never from the request body. Details never hold a system prompt or the text of a context entry, only their lengths. [Audit events](../audit/AUDIT-EVENTS.md) gives the envelope and the action names. `/v1/ai/credentials` and person-scope context entries emit no event.

### 3.4 Internal Dependencies

| Dependency Module | Interface Used | Purpose |
|-------------------|----------------|---------|
| Identity Resolution | `POST /v1/visible-persons`, `POST /v1/profiles/batch`, `GET /v1/me`, with the caller's bearer forwarded | Person authorization and the admin check |
| API Gateway | Signed JWT on every request | Caller, tenant and subject type; API-token scopes reach the v3 gear in the `roles` claim |
| Audit | Redpanda topic `insight.audit.events` through `insight-audit` | Events for AI settings and for every v3 write |
| dbt gold and identity layers | `insight.<family>_metric_observations`, `insight.<family>_metric_evidence`, `insight.metric_entity_cohorts_current`, `identity.person_map`, `identity.account_assignment`, `identity.identity_persons` | Readings, drilldown and person display names |
| dbt silver layer | `silver.class_person_absences`, `silver.contract_version` | Absence context on readings; a periodic, logged-only contract version check |
| Ingestion | `product_usage.usage_events` | Usage |

### 3.5 External Dependencies

#### ClickHouse

| Dependency Module | Interface Used | Purpose |
|-------------------|----------------|---------|
| insight-clickhouse | HTTP, bound parameters, per-query settings | Readings, drilldown, reports, usage writes and reads, person names, v3 metric runs and dataset writes |

#### MariaDB

| Dependency Module | Interface Used | Purpose |
|-------------------|----------------|---------|
| SeaORM | Connection pool, migrations, advisory lock | Analytics database: definitions, feedback, AI settings and keys. Database `insight_v3`: the v3 definitions, datasets, alerts and scoring |

#### Redis

| Dependency Module | Interface Used | Purpose |
|-------------------|----------------|---------|
| bullmq-official | BullMQ queues `insight-v3-alerts-evaluate`, `insight-v3-alerts-deliver`, `insight-v3-scoring-nightly` | Alert checks and deliveries, the nightly scoring run of each tenant |

#### Anthropic API

| Dependency Module | Interface Used | Purpose |
|-------------------|----------------|---------|
| reqwest | Messages API | AI explanation of one reading; the model calls of the v3 chat |

### 3.6 Interactions & Sequences

#### Metric Readings for People

**ID**: `cpt-insightspec-seq-analytics-query-person`

```mermaid
sequenceDiagram
    participant FE as Portal
    participant GW as API Gateway
    participant AA as Analytics API
    participant MDB as MariaDB
    participant IR as Identity Resolution
    participant CH as ClickHouse

    FE->>GW: POST /api/analytics/v1/metric-results
    GW->>AA: Forward with JWT
    AA->>AA: Verify JWT, read tenant and subject
    AA->>MDB: Load built-in definitions
    AA->>AA: Validate bounds, keys, views
    AA->>IR: POST /v1/visible-persons (forwarded bearer)
    IR-->>AA: Visible subset
    alt Any requested person not visible
        AA-->>FE: 403
    end
    par Readings
        AA->>CH: Parameterized SQL per view or batch, at most four at a time
        CH-->>AA: Rows, or a failure kept in that view's slot
    and Absences
        AA->>CH: Person absences, best effort
    end
    AA-->>FE: 200 with metrics and absence context
```

**Description**: Definitions are resolved before authorization so an unknown key is a 400 whatever the caller can see; no warehouse query runs until every requested person is visible.

#### Built-in Definitions Reach the Database

**ID**: `cpt-insightspec-seq-analytics-reconcile`

```mermaid
sequenceDiagram
    participant H as Helm hook
    participant M as analytics migrate
    participant MDB as MariaDB
    participant S as analytics server
    participant CH as ClickHouse

    H->>M: pre-install / pre-upgrade
    M->>MDB: Advisory lock, apply migrations
    M->>MDB: Reconcile registry.yaml into definition tables
    M->>MDB: Verify required CHECK constraints
    S->>MDB: Refuse to start if the ledger is behind or a CHECK is missing
    loop At boot and every five minutes
        S->>CH: Probe sources and definitions
        S->>MDB: Store status and observed dates
    end
```

**Description**: The server never changes schema or built-in definitions; it only reads them and records their validity.

### 3.7 Database schemas & tables

- [ ] `p1` - **ID**: `cpt-insightspec-db-analytics`

The analytics database is `mariadb.database` in a chart install and `analytics` in the compose stack. Migrations under `src/backend/services/analytics/src/migration` are the column-level source of truth.

#### Definition Tables

| Table | Holds | Written by | Read by |
|-------|-------|------------|---------|
| `metric_sources` | One row per source: kind, observation and evidence relation, schema status | Reconcile, validator | Registry, drilldown capability, listing |
| `metric_source_measures` | Measures per source with evidence granularity, alias collapse and presentation | Reconcile | Registry |
| `metric_source_dimensions` | Dimensions a source exposes | Reconcile | Registry |
| `metric_definitions` | Definitions: key, labels, format, direction, entity type, computation, transform, peer cohort key, enabled flag, schema status, observed dates | Reconcile, validator | Metric results, listing, drilldown, reports |
| `metric_definition_inputs` | Measure bindings by role | Reconcile | Registry, drilldown capability |
| `metric_definition_dimensions` | Dimensions a definition allows | Reconcile | Registry |
| `metric_definition_tags` | Tags per definition | Reconcile | Listing |

The catalogue holds built-in rows only. Each row has a NULL tenant and `origin = 'builtin'`. Requests and the validator read only rows with a NULL tenant. Only the reconcile step of `migrate` reads `origin`: it disables a built-in row that the registry no longer lists. The columns `insight_tenant_id` and `origin` stay for one release, because older replicas read them. A stored generated sentinel stands in for the NULL tenant, so a key is unique among built-in rows. CHECK constraints on these tables pin key shapes and enumerated values, and the startup probe refuses to run without them. Triggers reset a source's evidence status to unchecked when its relations, measures, granularity or presentation change.

The v3 gear keeps its tables in the database `insight_v3` (`analytics.v3.databaseName` in the chart). The [v3 design](../../../domain/insight-v3/specs/DESIGN.md#37-database-schemas--tables) lists them. `analytics migrate` applies the v3 migrations and heals the dataset tables in ClickHouse when the v3 gear is on.

#### Product Tables

| Table | Holds | Written by | Read by |
|-------|-------|------------|---------|
| `feedback` | Feedback submissions | `POST /v1/feedback` | Admin list |
| `ai_context_entries` | Context an explanation reads, per person or tenant-wide | `/v1/ai/context` | Explanation, listing |
| `ai_credentials` | A person's Anthropic key, sealed with a per-write nonce | `/v1/ai/credentials` | Explanation |
| `ai_settings` | The tenant's system prompt | `/v1/ai/settings` | Explanation |

### 3.8 Deployment Topology

- [ ] `p2` - **ID**: `cpt-insightspec-topology-analytics`

One Deployment behind the gateway, plus the `migrate` hook Job that runs before each install and upgrade. `global.insightV3Core.deploy` turns the v3 gear on in the same pods; its settings are under `analytics.v3`. One process listens on two ports:

| Port | Serves |
|------|--------|
| 8081 | REST: `/v1/...` for `/api/analytics`, `/v3/v1/...` for `/api/v3` |
| 8086 | The MCP server at `/mcp` and `/mcp/v3`, and the SQL HTTP endpoint |

Durable state lives in MariaDB, ClickHouse and, for the v3 queues, Redis; report exports spool to a pod-local temporary volume. Every concurrency cap — exports, drilldown queries, report generations, AI calls — is per process, so the effective limit grows with the replica count. Identity is called with the caller's bearer forwarded. The chart refuses the SQL API and `query_sql` in an install with more than one tenant, because they run raw SQL (`insight.validateSingleTenantFeatures`). The v3 gear filters each read by tenant, so the chart keeps it in such an install. The chart refuses v3 alerts there, because an alert destination belongs to the install, not to a tenant (#4777).

## 4. Additional Context

### Metric families specified beside this document

`specs/ai-cost/` carries the AI development cost family — PRD, design, decomposition and the audit behind them — with [ADR-0003](specs/ADR/0003-price-card-per-person-token-cost.md) on pricing. It specifies `insight.ai_cost_metric_evidence` and `insight.ai_cost_metric_observations`, a separate evidence family because seat measures are monthly snapshots rather than daily activity and one evidence relation binds per source. [Connector health](../connectors/specs/connector-health/DESIGN.md) carries the connector sync history read model in the connectors service. Those documents are written against the code they ship with; where they and this document disagree, they are the newer of the two.

### Known gaps

The code as it stands, recorded so a reader does not assume otherwise:

- **The SQL explorer reads across tenants.** It applies no tenant filter; it relies on its ClickHouse grants. The chart therefore refuses the SQL API and the MCP tool `query_sql` in an installation with more than one tenant.
- **No caching in the analytics gear.** Only the v3 gear uses Redis, for its queues.

### Metric passports

`passports.md` beside the registry is a generated, human-readable rendering of every built-in definition — source, inputs, formula and shape. A drift test fails when it and the registry disagree.

## 5. Traceability

- **API contracts**: [openapi.json](openapi.json) (`/api/analytics`), [openapi-v3.json](openapi-v3.json) (`/api/v3`)
- **v3 gear**: [DESIGN](../../../domain/insight-v3/specs/DESIGN.md), [ADR-0011](../../../domain/insight-v3/specs/ADR/0011-a-second-gear-in-analytics.md), [ADR-0012](../../../domain/insight-v3/specs/ADR/0012-metric-reads-keep-to-the-tenant.md)
- **Definition registry**: [registry.yaml](../../../../src/backend/services/analytics/src/domain/metric_definitions/registry.yaml)
- **Metric passports**: [passports.md](../../../../src/backend/services/analytics/src/domain/metric_definitions/passports.md)
- **ADRs**: [ADR/](specs/ADR/)
- **Metric families**: [ai-cost](specs/ai-cost/DESIGN.md)

| Design Element | Realized In |
|---|---|
| Definition Registry (3.2) | `src/backend/services/analytics/src/domain/metric_definitions/` |
| Definition Validator (3.2) | `src/backend/services/analytics/src/domain/metric_definitions/validator.rs` |
| Metric Results Compiler (3.2) | `src/backend/services/analytics/src/domain/metric_results/` |
| Visibility Gate (3.2) | `src/backend/services/analytics/src/domain/person_visibility.rs`, `src/backend/services/analytics/src/domain/metric_access.rs` |
| Evidence and Reports (3.2) | `src/backend/services/analytics/src/domain/metric_drilldown/`, `src/backend/services/analytics/src/domain/reports/` |
| SQL Explorer (3.2) | `src/backend/services/analytics/src/sql_explorer/`, `src/backend/services/analytics/src/domain/query_gate.rs` |
| Startup gates (2.2) | `src/backend/services/analytics/src/gear.rs`, `src/backend/services/analytics/src/infra/db/` |
| insight-v3-core Gear (3.2) | `src/backend/services/analytics/src/v3/`, `src/backend/services/analytics/src/api/v3_host.rs` |
| MCP server (3.3) | `src/backend/libs/insight-mcp/`, `src/backend/services/analytics/src/mcp.rs` |
