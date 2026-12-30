# Insight architecture

Insight collects data from the systems that a company uses: code hosts, task trackers, chat, HR directories and AI tools. It links the accounts of one person across these systems into one person record. It then calculates metrics for persons, teams and the organization, and shows them in a web app, over a REST API and over MCP.

This document gives the parts of Insight, the data that each part keeps, and the main flows. Read it first. Then read the design document of the part that you change (see [Design documents](#design-documents)).

Contents:

1. [Where the parts run](#where-the-parts-run)
2. [Components](#components)
3. [Data stores](#data-stores)
4. [Ingest flow](#ingest-flow)
5. [Sign-in flow](#sign-in-flow)
6. [Read flow](#read-flow)
7. [AI and MCP flow](#ai-and-mcp-flow)
8. [Push API for datasets](#push-api-for-datasets)
9. [Where tenancy is enforced](#where-tenancy-is-enforced)
10. [Design documents](#design-documents)

How to read the diagrams:

| Colour | Kind |
|---|---|
| Blue | Insight component: code in this repository |
| Purple | Third-party component that Insight deploys or uses in the cluster |
| Amber | Data store |
| Grey | External system or client, outside the cluster |

| Arrow | Flow |
|---|---|
| Thick red | Data |
| Thin black (light grey in the dark theme) | Control: a call or a command |
| Dotted blue | Authentication |

An arrow points from the part that starts the connection to the part that it calls.

Each diagram is also on [GitHub Pages](https://constructorfabric.github.io/insight/) as an SVG file with a legend, light and dark, for slides. The [`docs-diagrams`](../.github/workflows/docs-diagrams.yml) workflow makes them from `main`.

## Where the parts run

Insight runs in Kubernetes. The Helm chart [`charts/insight`](../charts/insight/README.md) installs the Insight services in one namespace. The chart does not install ClickHouse, MariaDB, Redis, Redpanda, Airbyte or Argo Workflows. These shared services run as separate Helm releases in an infrastructure namespace, or as managed services. [`deploy/gitops`](../deploy/gitops/README.md) is a sample layout that installs all of them: L0 is the cluster prerequisites, L2 is the shared services, L3 is the Insight chart.

The overview has its own legend. Clients are at the top and the data stores are at the bottom. All requests from outside go through one edge: the `gateway`. The only other public path is `/kc/realms` and `/kc/resources` of Keycloak, for the sign-in pages.

```mermaid
flowchart TB
    subgraph clients["Clients"]
        direction LR
        browser["Web browser"]
        agent["AI agent<br/>(MCP client)"]
        pusher["Push client<br/>(API token)"]
    end

    subgraph app["Insight namespace · charts/insight"]
        gateway["gateway<br/>edge, routes, auth check"]
        frontend["frontend<br/>web app files"]
        authn["authenticator<br/>sign-in, sessions, tokens"]
        keycloak["Keycloak<br/>identity broker"]
        analytics["analytics<br/>metrics, v3 dashboards, AI, MCP"]
        identity["identity-resolution<br/>accounts to persons"]
        connectors["connectors<br/>connector management"]
        gitproxy["git-cli-proxy<br/>git clone for connectors"]
    end

    idp["Company IdP<br/>(OIDC)"]
    llm["LLM<br/>(Anthropic API)"]
    channels["Alert channels<br/>Slack, Discord, Telegram, Zulip"]

    subgraph infra["Infrastructure namespace"]
        argo["Argo Workflows<br/>sync, then dbt"]
        airbyte["Airbyte<br/>connector runs"]
        redis[("Redis<br/>sessions, queues")]
        maria[("MariaDB<br/>app state")]
        ch[("ClickHouse<br/>warehouse")]
        redpanda[("Redpanda<br/>audit events")]
    end

    sources["Source systems<br/>code, tasks, chat, HR, AI tools"]

    browser --> gateway
    agent --> gateway
    pusher --> gateway
    browser -.-> keycloak
    gateway --> frontend
    gateway --> authn
    gateway --> analytics
    gateway --> identity
    gateway --> connectors
    authn -.-> keycloak
    keycloak -.-> idp
    connectors --> argo
    argo --> airbyte
    airbyte ==> sources
    airbyte --> gitproxy
    analytics --> llm
    analytics --> channels
    airbyte ==> ch
    authn ==> redis
    analytics ==> maria
    analytics ==> ch
    identity ==> maria
    analytics ==> redpanda
    airbyte ~~~ redis
    airbyte ~~~ maria
    airbyte ~~~ redpanda

    subgraph legend["Legend"]
        direction LR
        lgExt["External system"] -.->|"authentication"| lgInsight["Insight component"]
        lgInsight -->|"control"| lgThird["Third-party component"]
        lgThird ==>|"data"| lgStore[("Data store")]
        lgStore ~~~ lgNote["Arrow: from the caller"]
    end

    sources ~~~ legend

    classDef insight fill:#dbeafe,stroke:#2563eb,stroke-width:1.5px,color:#0f172a
    classDef third fill:#ede9fe,stroke:#7c3aed,stroke-width:1.5px,color:#0f172a
    classDef store fill:#fef3c7,stroke:#d97706,stroke-width:1.5px,color:#0f172a
    classDef ext fill:#f1f5f9,stroke:#64748b,stroke-width:1.5px,stroke-dasharray:4 3,color:#0f172a
    classDef plain fill:#f8fafc,stroke:#94a3b8,stroke-width:1px,color:#0f172a
    class gateway,frontend,authn,analytics,identity,connectors,gitproxy,lgInsight insight
    class keycloak,argo,airbyte,lgThird third
    class ch,maria,redis,redpanda,lgStore store
    class browser,agent,pusher,sources,idp,llm,channels,lgExt ext
    classDef note fill:transparent,stroke:transparent,color:#64748b
    class lgNote note
    style clients fill:transparent,stroke:#94a3b8,stroke-dasharray:6 4
    style app fill:transparent,stroke:#2563eb,stroke-width:2px
    style infra fill:transparent,stroke:#7c3aed,stroke-width:2px
    style legend fill:transparent,stroke:#94a3b8
    linkStyle 3,9,10,26 stroke:#0891b2,stroke-width:1.5px
    linkStyle 13,17,18,19,20,21,22,28 stroke:#e11d48,stroke-width:2.5px
```

The overview shows the main links to the data stores. All links are in [Data stores](#data-stores).

## Components

Each Insight service is a Rust binary on the gears framework, except `gateway` and `frontend`. The source is in [`src/backend/services`](../src/backend/services) and [`src/frontend`](../src/frontend/README.md).

| Component | Role | Stores |
|---|---|---|
| `gateway` | The single edge. OpenResty (nginx and Lua). It routes each path prefix to a service, changes a session cookie or an API token into a short-lived JWT, and limits the requests of each tenant. `routegen` makes the nginx configuration from the route table. | Cache in memory only |
| `frontend` | The web app: React, TanStack and Vite. An nginx pod serves the built files. The gateway sends `/` to it. | None |
| `authenticator` | Signs users in through Keycloak. Keeps sessions, issues the gateway JWT, keeps personal API tokens, and is the OAuth server for MCP clients. | Redis: sessions, OAuth grants. MariaDB: API tokens |
| Keycloak | The identity broker. One realm for each tenant. Each realm sends the user to the identity provider of the company and stamps the `tenant_id` claim. The chart requires it. | MariaDB database `keycloak` |
| `analytics` | Serves metrics and drilldowns for the web app, reports, AI features and the MCP server. It also runs the v3 gear ([`analytics/src/v3`](../src/backend/services/analytics/src/v3)): metric, widget and dashboard definitions, folders, sharing, datasets, scoring, alerts and AI chat. The v3 gear is on when `global.insightV3Core.deploy` is `true`. | ClickHouse: reads metrics, writes usage events and datasets. MariaDB: definitions, AI settings. Redis: v3 alert and scoring queues |
| `identity-resolution` | Links source accounts to persons. Keeps persons, profiles, roles, visibility and the org tree. The ingestion pipeline runs its image as the identity-seed step. | MariaDB database `identity`. ClickHouse: reads `identity_inputs`, writes `identity.identity_persons` |
| `connectors` | Manages connectors for the web app: schedules, runs, suspensions and health. It writes Argo CronWorkflows and connector Secrets through the Kubernetes API and reads job status from Airbyte. | MariaDB: schedules, runs. ClickHouse: reads sync history |
| `git-cli-proxy` | Clones git repositories and gives commit data to the git connectors. Each `/v1` request must have a bearer token. A NetworkPolicy can also limit callers to named namespaces; it is off by default. It has no gateway route. | Repository cache on a PVC. The PVC has `helm.sh/resource-policy: keep`, so it stays after `helm uninstall` |
| `reconcile-connectors` | An Argo CronWorkflow, every 15 minutes. It reads the descriptor of each connector and makes Airbyte match it: sources, connections and the ClickHouse destination. It also writes one CronWorkflow for each connection. | Airbyte configuration |
| Airbyte | Runs the connectors. Pulls data from the source systems and writes it to the bronze tables in ClickHouse. | Its own database |
| Argo Workflows | Runs the ingestion pipeline: sync, then dbt. | Kubernetes objects |
| dbt | Transforms bronze into staging, silver and gold. The project is in [`src/ingestion/dbt`](../src/ingestion/dbt). It runs as a step of the pipeline. | ClickHouse |

The connectors are in [`src/ingestion/connectors`](../src/ingestion/connectors), in folders by kind (git, task tracking, collaboration, HR directory, AI and others). Most are declarative Airbyte manifests (`connector.yaml`). Some have custom Python code.

Four services send audit events to the Redpanda topic `insight.audit.events` through the `insight-audit` library: `analytics`, `authenticator`, `connectors` and `identity-resolution`. See [AUDIT-EVENTS.md](components/backend/audit/AUDIT-EVENTS.md).

## Data stores

| Store | What it keeps |
|---|---|
| ClickHouse | The warehouse. `bronze_*`: one database for each connector, written by Airbyte. `staging`, `silver` and the gold database (operator-named): written by dbt. `identity`: identity inputs and the mirror of persons. `insight_datasets`: records that clients push. `product_usage`: usage events of the web app. `ingestion_history`: the history of syncs. |
| MariaDB | Application state, one database for each service. The analytics database (operator-named, `mariadb.database`): metric definitions, AI settings, feedback. `insight_v3`: v3 definitions, sharing, alerts and scoring. `authenticator`: API tokens. `connectors`: schedules and runs. `identity`: persons and roles. `keycloak`: Keycloak. |
| Redis | Sessions and OAuth grants of the authenticator. The v3 queues for alerts and nightly scoring. The Redis must persist its data. |
| Redpanda | Audit events. No component reads the topic yet. |

```mermaid
flowchart LR
    authn["authenticator"]
    analytics["analytics<br/>with the v3 gear"]
    identity["identity-resolution"]
    connectors["connectors"]
    keycloak["Keycloak"]
    airbyte["Airbyte"]
    dbt["dbt"]

    redis[("Redis<br/>sessions, queues")]
    maria[("MariaDB<br/>app state")]
    ch[("ClickHouse<br/>warehouse")]
    redpanda[("Redpanda<br/>audit events")]

    authn ==>|"sessions"| redis
    authn ==>|"API tokens"| maria
    analytics ==>|"queues"| redis
    analytics ==>|"definitions"| maria
    analytics ==>|"metrics, datasets"| ch
    identity ==>|"persons"| maria
    identity ==>|"persons mirror"| ch
    connectors ==>|"schedules, runs"| maria
    connectors ==>|"sync history"| ch
    keycloak ==>|"realms, users"| maria
    airbyte ==>|"bronze"| ch
    dbt ==>|"staging, silver, gold"| ch
    authn ==> redpanda
    analytics ==> redpanda
    identity ==> redpanda
    connectors ==> redpanda

    classDef insight fill:#dbeafe,stroke:#2563eb,stroke-width:1.5px,color:#0f172a
    classDef store fill:#fef3c7,stroke:#d97706,stroke-width:1.5px,color:#0f172a
    classDef third fill:#ede9fe,stroke:#7c3aed,stroke-width:1.5px,color:#0f172a
    class authn,analytics,identity,connectors insight
    class keycloak,airbyte,dbt third
    class redis,maria,ch,redpanda store
    linkStyle default stroke:#e11d48,stroke-width:2px
```

## Ingest flow

Data goes from a source system to gold in one Argo workflow for each connection. The workflow template is `ingestion-pipeline` in [`charts/insight/templates/ingestion`](../charts/insight/templates/ingestion).

1. `reconcile-connectors` registers the connection in Airbyte and writes a CronWorkflow for it. The `connectors` service changes the schedule, starts a sync now, or suspends the connector.
2. On schedule, the CronWorkflow starts the pipeline. The `airbyte-sync` step tells Airbyte to sync the connection.
3. Airbyte pulls the data from the source system and writes it to `bronze_<connector>` in ClickHouse. The git connectors get commit data through `git-cli-proxy`.
4. dbt builds the `staging` models of the connector and the `identity_inputs` model.
5. The identity-seed step resolves the new accounts to persons. It writes the persons to MariaDB and the mirror `identity.identity_persons` to ClickHouse. Each run seeds only the install tenant: after a sync of another tenant, the pipeline creates no persons for that tenant. See [Known limits](operations/MULTI-TENANT-INSTALL.md#known-limits).
6. dbt builds `silver` (one model for each kind of data, for all sources) and gold (metrics).

In the data path of the diagram, an arrow shows the direction of the data, and its number is the step of the pipeline. Each layer reads the layers before it. Bronze keeps the shape of the source. Silver has one shape for each kind of data. Gold has the metrics that the services read.

```mermaid
flowchart TB
    subgraph control["Control"]
        direction LR
        reconcile["reconcile-connectors<br/>every 15 min"]
        connectors["connectors<br/>service"]
        cron["CronWorkflow<br/>one for each connection"]
        reconcile -->|"writes"| cron
        connectors -->|"schedule, sync now"| cron
    end

    subgraph pipeline["Argo workflow ingestion-pipeline"]
        direction LR
        sync["1 · airbyte-sync"]
        stg["2 · dbt staging<br/>and identity_inputs"]
        seed["3 · identity-seed"]
        build["4 · dbt silver<br/>and gold"]
        sync --> stg --> seed --> build
    end

    subgraph data["Data path"]
        direction LR
        sources["Source systems"]
        gitproxy["git-cli-proxy"]
        airbyte["Airbyte"]
        bronze[("bronze_*")]
        staging[("staging")]
        idn[("identity")]
        maria[("MariaDB<br/>identity")]
        silver[("silver")]
        gold[("gold")]
        sources ==>|"API pull"| airbyte
        sources ==>|"git clone"| gitproxy ==> airbyte
        airbyte ==>|"1 · sync"| bronze
        bronze ==>|"2 · dbt"| staging
        staging ==>|"2 · dbt"| idn
        idn <==>|"3 · identity-seed"| maria
        staging ==>|"4 · dbt"| silver
        idn ==>|"4 · dbt"| silver
        silver ==>|"4 · dbt"| gold
    end

    control -->|"starts"| pipeline
    pipeline -->|"each step moves the data"| data

    classDef insight fill:#dbeafe,stroke:#2563eb,stroke-width:1.5px,color:#0f172a
    classDef third fill:#ede9fe,stroke:#7c3aed,stroke-width:1.5px,color:#0f172a
    classDef store fill:#fef3c7,stroke:#d97706,stroke-width:1.5px,color:#0f172a
    classDef ext fill:#f1f5f9,stroke:#64748b,stroke-width:1.5px,stroke-dasharray:4 3,color:#0f172a
    class connectors,reconcile,gitproxy,stg,seed,build insight
    class cron,sync,airbyte third
    class bronze,staging,idn,silver,gold,maria store
    class sources ext
    style control fill:transparent,stroke:#94a3b8,stroke-dasharray:6 4
    style pipeline fill:transparent,stroke:#7c3aed,stroke-width:2px
    style data fill:transparent,stroke:#d97706,stroke-width:2px
    linkStyle 2,3,4 stroke:#7c3aed,stroke-width:2px
    linkStyle 5,6,7,8,9,10,11,12,13,14 stroke:#e11d48,stroke-width:2.5px
```

## Sign-in flow

Every user signs in through Keycloak. The Host of the request selects the tenant, and each tenant has its own Keycloak realm. The realm sends the user to the identity provider of the company, or shows its own sign-in form. The setup is in [`deploy/HELM_DEPLOY.md`](../deploy/HELM_DEPLOY.md).

```mermaid
sequenceDiagram
    autonumber
    actor user as User
    participant browser as Web browser
    box rgba(37,99,235,0.12) Insight
        participant gateway as gateway
        participant authn as authenticator
        participant identity as identity-resolution
    end
    box rgba(124,58,237,0.12) Third party
        participant kc as Keycloak realm of the tenant
    end
    participant idp as Company IdP
    participant redis as Redis

    user->>browser: Open the tenant host
    browser->>gateway: GET /auth/login
    gateway->>authn: /auth/login
    authn-->>browser: Redirect to Keycloak
    browser->>kc: /kc/realms/<realm>/...
    kc-->>browser: Redirect to the company IdP
    browser->>idp: Sign in
    idp-->>browser: Redirect back to Keycloak
    browser->>kc: IdP answer
    kc-->>browser: Redirect to /auth/callback with a code
    browser->>gateway: GET /auth/callback
    gateway->>authn: /auth/callback
    authn->>kc: Exchange the code for tokens (tenant_id claim)
    authn->>identity: Find the person (internal lookup)
    authn->>redis: Write the session
    authn-->>browser: Set the __Host-sid cookie
```

The session cookie is the only credential that the browser keeps. The authenticator refuses a session of one tenant on the host of another tenant.

## Read flow

The web app reads data through the gateway. The gateway changes the session cookie into a short-lived JWT, and the service checks the JWT. A service never sees the cookie.

```mermaid
sequenceDiagram
    autonumber
    participant browser as Web browser
    box rgba(37,99,235,0.12) Insight
        participant gateway as gateway
        participant authn as authenticator
        participant analytics as analytics
    end
    box rgba(217,119,6,0.12) Data stores
        participant maria as MariaDB
        participant ch as ClickHouse
    end

    browser->>gateway: GET /api/analytics/v1/... with the cookie
    alt JWT for this session is not in the cache
        gateway->>authn: GET /internal/authz with the cookie and the Host
        authn-->>gateway: X-Gateway-Jwt (tenant, person, roles)
    end
    gateway->>analytics: GET /v1/... with Authorization: Bearer JWT
    Note over analytics: Checks the JWT with the gateway JWKS
    analytics->>maria: Read the definitions of the tenant
    analytics->>ch: Scoped query: insight_tenant_id = tenant
    ch-->>analytics: Rows of this tenant only
    analytics-->>browser: JSON
```

The gateway routes these path prefixes. The `/api` and `/mcp` routes are in [`gateway/helm/values.yaml`](../src/backend/services/gateway/helm/values.yaml). `routegen` adds `/auth/` and the `/.well-known/` OAuth paths itself.

| Path prefix | Service | Note |
|---|---|---|
| `/` | `frontend` | Web app files |
| `/auth/` | `authenticator` | Sign-in, sessions, OAuth server. No JWT exchange |
| `/api/authenticator` | `authenticator` | API tokens. Only `/v1/` paths; others get 404 |
| `/api/analytics` | `analytics` | Metrics, reports, AI |
| `/api/v3` | `analytics` (v3 gear) | Dashboards, metrics, datasets, alerts. Also takes an API token |
| `/api/identity` | `identity-resolution` | Persons, profiles, org tree |
| `/api/connectors` | `connectors` | Connector management |
| `/api/sql/query` | `analytics` | SQL API. Single-tenant installs only |
| `/mcp`, `/mcp/v3` | `analytics` | MCP server |

## AI and MCP flow

Insight uses an LLM in two places, both in `analytics`:

- **AI explain** (`/api/analytics/v1/ai/explain`) sends metric results to the LLM and returns a text. It runs no SQL.
- **v3 chat** (`/api/v3/v1/chat`) asks the LLM for a metric definition. The LLM writes `MetricQuery` JSON, not SQL. The v3 compiler builds the SQL from it.

The LLM is the Anthropic Messages API. Each tenant can turn AI off. Two rules select the key:

- AI explain uses the deployment key when it is set. Without it, explain uses the personal key of the caller: `ai_credentials` keeps one key for each person in a tenant.
- v3 chat uses only the deployment key. Without the deployment key, chat does not work.

The MCP server is in `analytics`. AI agents connect to it through the gateway:

- `/mcp` serves the tool `query_sql`. It runs read-only SQL as the ClickHouse user `insight_mcp`. It is single-tenant only: the chart refuses it in an install with more than one tenant.
- `/mcp/v3` serves the v3 authoring tools: metrics, dashboards, datasets. These tools keep to the tenant of the caller.

An MCP client gets its token from the OAuth server of the authenticator, or uses a personal API token on `/mcp/v3`. See [`deploy/MCP_AUTHENTICATION.md`](../deploy/MCP_AUTHENTICATION.md).

```mermaid
flowchart LR
    browser["Web browser"]
    agent["AI agent<br/>(MCP client)"]

    subgraph app["Insight"]
        direction TB
        gateway["gateway"]
        authn["authenticator<br/>OAuth server"]
        subgraph analytics["analytics"]
            direction TB
            explain["AI explain"]
            chat["v3 chat"]
            mcp["MCP server<br/>query_sql, v3 tools"]
            compiler["v3 MetricQuery<br/>compiler"]
        end
    end

    llm["LLM<br/>(Anthropic API)"]
    ch[("ClickHouse")]

    gateway -.->|"OAuth"| authn
    browser -->|"/api/analytics, /api/v3"| gateway
    agent -->|"OAuth, /mcp, /mcp/v3"| gateway
    gateway --> explain
    gateway --> chat
    gateway --> mcp
    explain -->|"metric results"| llm
    chat -->|"prompt"| llm
    llm -.-|"MetricQuery JSON"| chat
    chat --> compiler
    mcp --> compiler
    compiler ==>|"scoped SQL"| ch
    mcp ==>|"query_sql<br/>single tenant only"| ch

    classDef insight fill:#dbeafe,stroke:#2563eb,stroke-width:1.5px,color:#0f172a
    classDef store fill:#fef3c7,stroke:#d97706,stroke-width:1.5px,color:#0f172a
    classDef ext fill:#f1f5f9,stroke:#64748b,stroke-width:1.5px,stroke-dasharray:4 3,color:#0f172a
    class gateway,authn,explain,chat,mcp,compiler insight
    class ch store
    class browser,agent,llm ext
    style app fill:transparent,stroke:#2563eb,stroke-width:2px
    style analytics fill:transparent,stroke:#60a5fa,stroke-dasharray:4 3
    linkStyle 0 stroke:#0891b2,stroke-width:1.5px
    linkStyle 8 stroke:#e11d48,stroke-width:1.5px
    linkStyle 11,12 stroke:#e11d48,stroke-width:2.5px
```

## Push API for datasets

A client can push its own records into Insight. An administrator declares a dataset first with `PUT /api/v3/v1/datasets/{name}`. The client then sends records to `POST /api/v3/v1/raw-data` or `POST /api/v3/v1/raw-data/batch` with a personal API token. The owner of the token must be an administrator of the tenant, and the token must have the scope `v3:data-write`. The authenticator refuses a token whose owner is not an administrator, so the gateway answers `401`. A token without `v3:data-write` gets `403` from `analytics`. The push stops when the owner loses the admin role. The gateway can keep an exchanged token for up to 5 seconds; in that time `analytics` checks the role again and answers `403`. The records go to a table in the ClickHouse database `insight_datasets`. v3 metrics can read this table. See [`deploy/RAW_DATA_INGEST.md`](../deploy/RAW_DATA_INGEST.md).

```mermaid
sequenceDiagram
    autonumber
    participant client as Push client
    box rgba(37,99,235,0.12) Insight
        participant gateway as gateway
        participant authn as authenticator
        participant v3 as analytics (v3 gear)
    end
    participant ch as ClickHouse insight_datasets

    client->>gateway: POST /api/v3/v1/raw-data with an API token
    gateway->>authn: /internal/api-token/authz
    authn-->>gateway: JWT with the token scopes and the tenant
    gateway->>v3: POST /v3/v1/raw-data with the JWT
    Note over v3: Requires an admin token owner,<br/>then the v3:data-write scope
    v3->>ch: INSERT with insight_tenant_id from the JWT
    v3-->>client: 204, or problem JSON on an error
```

The tenant of each record comes from the token, never from the request body.

## Where tenancy is enforced

One install can serve many tenants. A tenant is an entry in the chart value `tenants`. The runbook is [`MULTI-TENANT-INSTALL.md`](operations/MULTI-TENANT-INSTALL.md).

| Layer | Control |
|---|---|
| Edge | The Host of the request selects the tenant. The gateway sends the Host to the authenticator. The authenticator refuses a session or an API token of another tenant. The gateway limits the requests of each tenant. |
| Token | The gateway JWT carries one `tenant_id`. Keycloak stamps it for each realm. The services take the tenant only from the checked JWT. |
| Warehouse | Each table has the column `insight_tenant_id` ([ADR-0003](shared/glossary/ADR/0003-insight-prefixed-tenant-id.md)). Most reads for a tenant go through `Client::scoped` of the `insight-clickhouse` library. It adds `insight_tenant_id = <tenant>` to each table that a query reads and refuses a table without the column. It also sets a quota key for each tenant. Some reads write the tenant filter themselves (`tenant_query`, or `system_query` with `insight_tenant_id = ?`), for example the v3 dataset pages, the identity-seed input reader and the identity persons mirror. The SQL API (`query_sql`) reads the rows of every tenant; see the Chart row. |
| v3 queries | `MetricQuery` is JSON. The compiler builds all SQL, adds the tenant to each table, and refuses bronze, `staging` and `system`. The query also goes through `Client::scoped`. |
| Application state | MariaDB tables of analytics, v3 and identity have a tenant column. Each read and write uses the tenant of the caller. |
| Chart | The chart refuses features that read all tenants when `tenants` has more than one entry: the SQL API, MCP `query_sql` and v3 alerts. |
| Ingestion | Each connection belongs to one tenant. Its records carry `insight_tenant_id` from bronze to gold. Limit: the identity-seed step seeds only the install tenant, so the pipeline creates no persons for another tenant ([Known limits](operations/MULTI-TENANT-INSTALL.md#known-limits)). |

## Design documents

| Component | Documents |
|---|---|
| `gateway` | [DESIGN](components/backend/gateway/DESIGN.md) |
| `authenticator` | [PRD](components/backend/authenticator/PRD.md), [DESIGN](components/backend/authenticator/DESIGN.md) |
| `analytics` | [DESIGN](components/backend/analytics/DESIGN.md), [AI cost](components/backend/analytics/specs/ai-cost/DESIGN.md) |
| v3 gear in `analytics` | [PRD](domain/insight-v3/specs/PRD.md), [DESIGN](domain/insight-v3/specs/DESIGN.md), [alerts](domain/insight-v3/specs/alerts/DESIGN.md), [sharing](domain/insight-v3/specs/sharing/DESIGN.md) |
| `identity-resolution` | [Domain DESIGN](domain/identity-resolution/specs/DESIGN.md), [service DESIGN](components/backend/identity-resolution/identity/specs/DESIGN.md) |
| `connectors` | [PRD](components/backend/connectors/specs/PRD.md), [DESIGN](components/backend/connectors/specs/DESIGN.md), [connector health](components/backend/connectors/specs/connector-health/DESIGN.md) |
| `frontend` | [Portal UI](components/frontend/portal-ui.md) |
| Ingestion | [`src/ingestion/README.md`](../src/ingestion/README.md), [`deploy/CONNECTORS.md`](../deploy/CONNECTORS.md) |
| Audit | [AUDIT-EVENTS.md](components/backend/audit/AUDIT-EVENTS.md) |

Some design documents do not agree with the code. [`components/backend/README.md`](components/backend/README.md) lists the known differences. The generated `openapi.json` of each service is correct when a document and the code do not agree.
