---
status: draft
date: 2026-12-23
---

> [!NOTE]
> Keep this DESIGN very brief — short sections, no filler.

# DESIGN -- Insight v3 Core Service

- [ ] `p3` - **ID**: `cpt-insightspec-v3-design-core`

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
- [4. Additional context](#4-additional-context)
  - [Test strategy](#test-strategy)
  - [Open questions](#open-questions)
- [5. Traceability](#5-traceability)

<!-- /toc -->

## 1. Architecture Overview

### 1.1 Architectural Vision

Build on gears as much as possible: where a gear covers a capability, compose it instead of writing our own.

### 1.2 Architecture Drivers

TBD

#### Functional Drivers

Functional requirements and their IDs are in [PRD §5](./PRD.md#5-functional-requirements). Design responses: TBD.

#### Architecture Decision Records

| ADR | Decision |
|-----|----------|
| `cpt-insightspec-v3-adr-separate-service` | Superseded by `cpt-insightspec-v3-adr-second-gear-in-analytics` |
| `cpt-insightspec-v3-adr-second-gear-in-analytics` | `insight-v3-core` runs as a second gear in the analytics binary, under `/v3` |
| `cpt-insightspec-v3-adr-frontend-left-untouched` | The existing frontend is left alone; the new pages sit beside it |
| `cpt-insightspec-v3-adr-schema-driven-widgets` | Widgets are described by a schema, not written as code |
| `cpt-insightspec-v3-adr-a-table-per-ingest-stream` | Superseded by `cpt-insightspec-v3-adr-a-table-per-dataset` |
| `cpt-insightspec-v3-adr-a-table-per-dataset` | Each dataset is one ClickHouse table, named by the service, with the tenant first in the sorting key |
| `cpt-insightspec-v3-adr-definitions-addressed-by-identity` | Definitions are keyed by a generated identity; names are labels ([sharing design](./sharing/DESIGN.md)) |

#### NFR Allocation

| NFR | Design response |
|-----|-----------------|
| `cpt-insightspec-v3-nfr-efficiency` | TBD |
| `cpt-insightspec-v3-nfr-reliability` | TBD |
| `cpt-insightspec-v3-nfr-performance` | TBD |
| `cpt-insightspec-v3-nfr-security` | TBD |
| `cpt-insightspec-v3-nfr-versatility` | TBD |

### 1.3 Architecture Layers

| Layer | Responsibility | Technology |
|-------|---------------|------------|
| Presentation | Any page renders widgets from a JSON schema | React 19 + TypeScript |
| Application | Dataset ingest and read; metric, widget and dashboard definitions; alerts, scoring, chat | Rust module `src/v3` of the analytics crate, run as the gear `insight-v3-core` ([analytics design](../../../components/backend/analytics/DESIGN.md)) |
| Infrastructure | Definitions; dataset records and warehouse reads; alert and scoring queues | MariaDB database `insight_v3`; ClickHouse; Redis |

## 2. Principles & Constraints

### 2.1 Design Principles

#### Gears First

- [ ] `p2` - **ID**: `cpt-insightspec-v3-principle-gears-first`

Where a gear covers a capability, compose it instead of writing our own.

#### Widgets Are Schema, Not Code

- [ ] `p1` - **ID**: `cpt-insightspec-v3-principle-schema-driven`

Widgets are described by a JSON schema and the frontend renders from that schema, so a new widget type is a schema change.

#### Ingest Does Not Know the Shape

- [ ] `p1` - **ID**: `cpt-insightspec-v3-principle-shape-agnostic-ingest`

The ingest side accepts data without knowing its shape; interpretation happens on read.

### 2.2 Constraints

#### TBD

- [ ] `p1` - **ID**: `cpt-insightspec-v3-constraint-tbd`

TBD



## 3. Technical Architecture

### 3.1 Domain Model

- Dataset — a named set of records with declared columns and their types, stored in one ClickHouse table.
- Record — one row of a dataset, written through `/v1/raw-data` or `/v1/raw-data/batch`.
- Metric — a named calculation over raw data.
- Widget — any visual representation of data over chosen columns.
- Dashboard — a named, addressable page arranging widgets.
- Folder — a named group of dashboards, one level deep; a dashboard is in at most one.
- Tag — a label on dashboards; a dashboard carries several, and a tag exists while a dashboard carries it.
- Pin — one person's shortcut to a dashboard, listed in their Dashboards pane.
- Alert — a condition on a metric plus where to send it when it fires.

### 3.2 Component Model

#### insight-v3-core Service

- [ ] `p1` - **ID**: `cpt-insightspec-v3-component-core-service`

##### Why this component exists

TBD

##### Responsibility scope

Ingests raw data, serves reads, and owns metric, widget, dashboard and alert definitions.

##### Responsibility boundaries

TBD

##### Related components (by ID)

- `cpt-insightspec-v3-component-ai-chat` — serves it the same contracts the UI uses

#### AI Chat

- [ ] `p2` - **ID**: `cpt-insightspec-v3-component-ai-chat`

##### Why this component exists

TBD

##### Responsibility scope

Answers questions, and creates metrics, widgets, dashboards and alerts.

##### Responsibility boundaries

Does not hold a model key or a model name. Each Messages request goes to the host trait `AiModel`; the analytics service adds its deployment key and model, applies the per-tenant AI switch and the shared cap on calls in flight ([analytics design](../../../components/backend/analytics/DESIGN.md)).

##### Related components (by ID)

- `cpt-insightspec-v3-component-core-service` — reads and writes definitions through it

### 3.3 API Contracts

The contract is the OpenAPI spec the service serves and commits, not a list in this file.

**Technology**: OpenAPI, served by the api-gateway gear

**Location**: [docs/components/backend/analytics/openapi-v3.json](../../../components/backend/analytics/openapi-v3.json). `analytics openapi-v3` prints it, and the test `committed_openapi_document_is_current` fails when the committed copy is stale. The gateway serves these routes at `/api/v3`; the analytics service serves them at `/v3`.

### 3.4 Internal Dependencies

- Usage recording and reporting already exist in the analytics service: [src/backend/services/analytics/src/api/usage.rs](../../../../src/backend/services/analytics/src/api/usage.rs). Its summary reports opens and people per event target, per page and per person.

### 3.5 External Dependencies

- ClickHouse — dataset tables in `insight_datasets`; metric reads from every database except `bronze*`, `staging`, `system` and `information_schema` ([ADR-0012](./ADR/0012-metric-reads-keep-to-the-tenant.md)).
- MariaDB — the database `insight_v3`.
- Redis — BullMQ queues for alert checks, alert deliveries and the nightly scoring run.
- Identity Resolution — the caller, the people a caller may see, and profile fields for scoring, through `insight-identity`.

### 3.6 Interactions & Sequences

#### TBD

**ID**: `cpt-insightspec-v3-seq-tbd`

TBD

### 3.7 Database schemas & tables

- [ ] `p1` - **ID**: `cpt-insightspec-v3-db-clickhouse`

#### Dataset tables

**ID**: `cpt-insightspec-v3-dbtable-raw-data`

Each dataset is one table in the ClickHouse database `insight_datasets`, named `ds_<name>_<uuidv7>` ([ADR-0013](./ADR/0013-a-table-per-dataset.md)). An administrator creates it through `PUT /v1/datasets/{name}`; the MariaDB row in `datasets` keeps its name, its body with the columns, and the name of its physical table. `insight_tenant_id` is the first column of each table and the first column of its `ORDER BY`. The service stamps it from the session on each insert. A dataset name is unique in its tenant. [store/dataset_tables.rs](../../../../src/backend/services/analytics/src/v3/store/dataset_tables.rs) holds the table shape. `analytics migrate` heals older dataset tables: [src/backend/services/analytics/src/v3/migration.rs](../../../../src/backend/services/analytics/src/v3/migration.rs).

- [ ] `p2` - **ID**: `cpt-insightspec-v3-db-definitions`

#### Definitions store (MariaDB)

Metric, widget, dashboard and dataset definitions, one table per kind. The scripts are in [src/backend/services/analytics/src/v3/store/definitions/sql/](../../../../src/backend/services/analytics/src/v3/store/definitions/sql/).

Every table of the definitions store and of the scoring store starts with `insight_tenant_id` (`BINARY(16)`). Every primary, unique and secondary key starts with this column. Every foreign key is `(insight_tenant_id, x)`, so a row cannot point at a row of another tenant. Each store statement names the tenant of the caller. The migration [m20261221_000017_insight_tenant_id.rs](../../../../src/backend/services/analytics/src/v3/store/definitions/migration/m20261221_000017_insight_tenant_id.rs) adds the column with the install tenant as its default. The migration [m20261224_000018_tenant_without_default.rs](../../../../src/backend/services/analytics/src/v3/store/definitions/migration/m20261224_000018_tenant_without_default.rs) drops the default, so an insert without the tenant fails.

#### Table: folders

**ID**: `cpt-insightspec-v3-dbtable-folders`

A folder is a row of its own, so an empty folder exists. `folder_entries` links a folder to each dashboard in it, by the dashboard id, outside the body of the dashboard. So a whole-body write — the UI's `PUT` or the MCP `put_dashboard` — leaves the folders of the dashboard alone. Deleting a folder or a dashboard deletes its entries. Implements `cpt-insightspec-v3-fr-dashboard-folders`.

#### Table: tags

**ID**: `cpt-insightspec-v3-dbtable-tags`

A tag is a row of its own with one spelling, unique by the same collation as folders; `dashboard_tags` links it to dashboards by name. Setting a dashboard's tags replaces the whole set in one transaction, reuses an existing tag's spelling, and deletes a tag no dashboard carries any more. Like the folder, the tags sit outside the body: a whole-body write leaves them alone, and a rename carries them to the new name. Implements `cpt-insightspec-v3-fr-dashboard-tags`.

#### Table: dashboard_pins

**ID**: `cpt-insightspec-v3-dbtable-dashboard-pins`

A pin is a row of (person, dashboard name), so each person has their own list, in the order they pinned. Deleting a dashboard drops its pins, and a rename carries them to the new name, as it carries the folder and tags. Implements `cpt-insightspec-v3-fr-dashboard-pins`.

- [ ] `p2` - **ID**: `cpt-insightspec-v3-db-scoring`

#### Scoring store (MariaDB)

Roles, the role rows of each person, the main role rule, formulas and scoring runs. The schema is in two migrations: [m20261209_000015_scoring_roles.rs](../../../../src/backend/services/analytics/src/v3/store/definitions/migration/m20261209_000015_scoring_roles.rs) and [m20261210_000016_scoring_open_rows.rs](../../../../src/backend/services/analytics/src/v3/store/definitions/migration/m20261210_000016_scoring_open_rows.rs).

Each write to these tables locks the row of its tenant in `scoring_main_role_rule` first. Thus the role changes and the run of one tenant have one order.

#### Table: scoring_role

**ID**: `cpt-insightspec-v3-dbtable-scoring-role`

A role is a row with an id and a name that is unique in its tenant. `formula_id` names the formula that scores the role. A role with no `formula_id` is not scored. The service adds the roles IC and Manager to each tenant.

#### Table: scoring_formula_version

**ID**: `cpt-insightspec-v3-dbtable-scoring-formula-version`

Each save of a formula for a role adds one row. `(insight_tenant_id, role_id, version)` is unique, and the first version of a role is 1. `document` holds the formula as JSON. The `id` in that document is the value that `scoring_role.formula_id` names. A run scores a role with the latest version whose document `id` equals the `formula_id` of the role. The service does not change or delete a row.

#### Table: scoring_person_role

**ID**: `cpt-insightspec-v3-dbtable-scoring-person-role`

A row gives one role to one person for a period. `kind` is `main` or `additional`. `source` is `admin`, `rule` or `default`. A main row with no `role_id` is an administrator choice of no main role.

A row is open while `valid_to` is NULL. A change closes the open row with the date of the change and adds a new row. The service deletes no row, so the table keeps the full role history of each person.

`valid_from` is NULL in the first main row of a person when no run is stored. For a role row that starts after the start of the published window, the run gives no previous score.

Each read loads only the rows that it uses:

| Read | Rows | Index |
|------|------|-------|
| The list view, a run, a role delete | The open rows | `scoring_person_role_open (insight_tenant_id, valid_to)` |
| The profile view | The open rows of one person | `scoring_person_role_person (insight_tenant_id, person_id, kind, valid_to)` |
| `list_person_roles`, a role change of one person | All rows of one person | `scoring_person_role_person (insight_tenant_id, person_id, kind, valid_to)` |

The previous score and the peers of the comparison window use the open rows.

#### Table: scoring_main_role_rule

**ID**: `cpt-insightspec-v3-dbtable-scoring-main-role-rule`

The table holds one row for each tenant. `source` and `field_name` name the profile field that a run reads for each person. `cases` is a JSON list of a regex and a role. The first case that matches the field value gives the main role. `default_role_id` gives the main role when no case matches. An administrator main row has priority over the rule.

#### Table: scoring_role_run

**ID**: `cpt-insightspec-v3-dbtable-scoring-role-run`

Each published run is one row. `document` holds these items:

- the window and the comparison window;
- the roster;
- the role rows of the run;
- one report for each scored role.

The run row and the role row changes of the run are stored in one transaction. At each publish, the service keeps the newest runs and deletes the others. `scoring.runs_kept` sets the number, and the default is 90.

#### Upgrade from the scoring of one formula

The migration `m20261209_000015_scoring_roles` drops the tables `scoring_config_version` and `scoring_run` and copies no row. The saved formula and the stored runs of the previous scoring are removed. The roles IC and Manager start with their default formulas. No run is stored after the upgrade, so the first main row of a person has `valid_from` NULL. The first run calculates the previous score from its comparison window and gives the change.

### 3.8 Deployment Topology

The gear runs in the pods of the analytics service; there is no separate v3 Deployment. The [analytics design](../../../components/backend/analytics/DESIGN.md#38-deployment-topology) gives the ports, the chart switch and the limits.


## 4. Additional context

### Test strategy

Five families, matching what Insight already runs in CI:

- Unit tests per crate and per frontend package, line coverage above 80%.
- API contract tests against the OpenAPI spec, covering the status codes each endpoint declares.
- Metric tests — one per built-in metric definition, as today. Metrics created at runtime are validated when created; there is no test per user-created metric.
- End-to-end UI journeys against the deployed stand.
- Dependency, code, secret and image scans on every pull request.

Metrics come from three sources: the dev stand during regression, our own usage, and customer stands that opt in.

### Open questions

- Can a customer bring their own AI subscription — a team plan of their own — instead of using ours?

## 5. Traceability

- **PRD**: [PRD.md](./PRD.md)
- **DECOMPOSITION**: [DECOMPOSITION.md](./DECOMPOSITION.md)
- **ADRs**: [ADR/](./ADR/)
