# Multi-tenancy

In plain words: what it takes for one Insight install to serve many tenants, who manages what, how people sign in, and how the data of one tenant stays away from other tenants. Tracking: design issue [#4299](https://github.com/constructorfabric/insight/issues/4299), gaps EPIC [#4376](https://github.com/constructorfabric/insight/issues/4376).

## TL;DR

- Today an install serves exactly one tenant for data and sign-in provisioning. Its id is a chart value (`authenticator.oidc.defaultTenantId`).
- The goal is many tenants in one install:
  - the tenant registry is the `tenants:` chart value. An operator with access to the cluster values adds and removes tenants there and deploys;
  - each tenant entry names the first admins of the tenant;
  - the tenant admin is a person with the `admin` role in a tenant. The tenant admin adds the connectors of the tenant in the portal and manages its roles.
- Every tenant has its own subdomain, for example `acme.insight.example`. Its sign-in page lists the identity providers that tenant uses, and the user picks one.
- Every tenant signs in through an identity provider. Keycloak brokers to those providers and stamps the tenant into the token. Every tenant has its own Keycloak realm.
- All tenants share the same warehouse tables. Every row has a tenant column.
- Every read of tenant data goes through the scoped read of `insight-clickhouse`. It parses the SQL and lists every table that the SQL reads. ClickHouse then filters each of these tables to the tenant of the caller.
- Queries that users and the AI write also get a check against a catalogue of silver and gold before they run. This check does not exist yet.
- Bronze is an input for dbt only. No user, admin or AI query reads it.
- A semantic layer describes silver and gold for the AI: a catalogue generated from dbt, plus the predefined metrics.
- Data isolation must land before a second tenant exists in an install.

## Where things stand

State of `main` on 2026-12-15.

- **The tenant is a chart value.** It is set by `authenticator.oidc.defaultTenantId`. The chart refuses the old copies (`global.tenantDefaultId`, `ingestion.reconcile.tenantId`, `identityResolution.seed.tenantDefaultId`). The Keycloak config job pins this one value in every login, and the services and jobs in [Remove the chart tenant](#remove-the-chart-tenant) read it.
- **The tenant registry is the `tenants:` chart value** ([#389](https://github.com/hello1101n/insight/pull/389), [#4384](https://github.com/constructorfabric/insight/issues/4384)). Each entry has the realm, tenant UUID, host, display name, identity providers and `admins`. The chart refuses the old keys `keycloakConfig.tenants` and `authenticator.oidc.brokeredIdps`.
- **Keycloak and the authenticator know many tenants.** The chart renders one Keycloak realm for each tenant ([#4455](https://github.com/constructorfabric/insight/issues/4455)). The Keycloak config Job runs on each install and upgrade, so a change in the list updates Keycloak. The authenticator gets one host for each tenant and refuses a token whose tenant is not the tenant of the host ([#4456](https://github.com/constructorfabric/insight/issues/4456)). Each identity provider of a tenant has a source type and an external-ID claim ([#4457](https://github.com/constructorfabric/insight/issues/4457)).
- **Each tenant gets its first admins from `tenants:`.** The seed Job of section 2 seeds them ([#391](https://github.com/hello1101n/insight/pull/391)). Sign-in provisioning accepts the tenant of the token, not only the chart tenant ([#4466](https://github.com/constructorfabric/insight/issues/4466)).
- **Custom roles belong to their tenant** ([#4381](https://github.com/constructorfabric/insight/issues/4381)). Built-in roles, for example `admin`, have no tenant.
- **Connectors are K8s Secrets.** Someone with cluster access applies them, and the reconcile job turns them into Airbyte and Argo objects, stamping them with the install-wide tenant. There is no API or UI for creating a connector yet: connector management in the portal is specified, not built (`docs/components/backend/connectors/specs/management/SPEC.md`, [#4387](https://github.com/constructorfabric/insight/issues/4387)). Reconcile stops when the tenant is empty, and it deletes only the sources of its own tenant ([#289](https://github.com/hello1101n/insight/pull/289)).
- **The tenant column is in every table.** Every staging, silver and gold model writes a non-Nullable `insight_tenant_id` and has a `not_null` test on it ([#267](https://github.com/hello1101n/insight/pull/267), [#268](https://github.com/hello1101n/insight/pull/268)). The sort key of every gold table starts with the tenant. No silver table does: all 79 sort by `unique_key` ([#2087](https://github.com/constructorfabric/insight/issues/2087)).
- **The cutover to one canonical tenant UUID is done** ([#116](https://github.com/hello1101n/insight/pull/116)) and its one-shot code is removed ([#258](https://github.com/hello1101n/insight/pull/258)). The ClickHouse floor refuses a warehouse that still has the old `tenant_id` or `source_id` columns.
- **`identity.identity_persons` has one partition for each tenant** ([#133](https://github.com/hello1101n/insight/pull/133)). The persons sync replaces the partition of each tenant on its own.
- **Sign-in is bound to one tenant.** Every install signs in through the Keycloak broker: the chart refuses to render without it ([#292](https://github.com/hello1101n/insight/pull/292)). The authenticator reads the tenant only from the `tenant_id` claim and refuses a token without it ([#292](https://github.com/hello1101n/insight/pull/292), [#295](https://github.com/hello1101n/insight/pull/295)). Sessions and service tokens carry one UUID tenant ([#234](https://github.com/hello1101n/insight/pull/234)). Sign-in and view-as look up persons only in the tenant of the token ([#273](https://github.com/hello1101n/insight/pull/273)). The git CLI proxy takes the tenant from a signed token, not from a header ([#239](https://github.com/hello1101n/insight/pull/239)). Each field-value-map bundle loads under its own tenant ([#232](https://github.com/hello1101n/insight/pull/232)).
- **The scoped read exists** ([#264](https://github.com/hello1101n/insight/pull/264), section 1.4). These paths use it:
  - analytics: metric results, reports, drilldown, usage, person names, custom metric SQL;
  - identity-resolution: evidence reads in requests;
  - connectors: ingestion intensity ([#337](https://github.com/hello1101n/insight/pull/337)).
- **Each service has its own ClickHouse user** ([#352](https://github.com/hello1101n/insight/pull/352)). Only the deploy hooks use the admin user. All tenants share these users. Analytics reads as `presentation`, which can also read bronze. The insight-v3-core reader keeps `SELECT ON *.*`.
- **Some paths still read with no tenant scope** (`system_query`):

| Path | Who can use it | Tenant scope today |
|---|---|---|
| analytics MCP `query_sql` | admin | none; it can also read bronze |
| SQL API `POST /api/sql/query` | holder of the install-wide token | none |
| insight-v3-core metrics (MCP, UI, chat) | admins write, all users run | none; its reader role has `SELECT ON *.*` |

Saved queries are removed: their table is dropped. Custom metric SQL is now scoped, and only admins can create or change it ([#229](https://github.com/hello1101n/insight/pull/229)).

## What needs to be done

### 1. Data isolation

Rows of different tenants never mix, and no query can read the rows of another tenant.

#### 1.1 Data

- One tenant value end to end.
- One tenant column, `insight_tenant_id`, in every staging, silver and gold table. Done ([#2087](https://github.com/constructorfabric/insight/issues/2087)).
- The sort key of each silver and gold table starts with `insight_tenant_id`, so a tenant filter reads only the rows of that tenant. Done for gold. Silver sorts by `unique_key` and needs a rebuild.
- Tenant-scoped dbt.
- A job that writes a whole table, for example the persons sync of identity-resolution into `identity.identity_persons`, uses one partition for each tenant (`PARTITION BY insight_tenant_id`; done for the persons sync in [#133](https://github.com/hello1101n/insight/pull/133)). The job replaces the partition of one tenant at a time (`REPLACE PARTITION`). Thus a sync of one tenant does not touch the rows of other tenants, and a failure stays in one tenant.
- Tenant-aware MariaDB through the gears ORM.

#### 1.2 Who reads which layer

```mermaid
flowchart LR
    C[Connectors] -->|write| B[(bronze)]
    B -->|read| DBT[dbt]
    DBT -->|write| S[(staging / silver / gold)]
    S --> M[Predefined metrics<br/>analytics registry]
    S --> SR[Scoped read<br/>insight-clickhouse]
    M --> SR
    SR --> UI[UI and dashboards]
    CC[Catalogue check] --> SR
    AI[AI chat, MCP, SQL API,<br/>custom metrics] --> CC
    B -. no query path .-x SR
```

- **Bronze** holds raw JSON payloads. It is dirty and noisy. Only dbt reads it.
- **Predefined metrics** are queries that we write and review: the analytics registry. They add the tenant filter themselves, and they also run through the scoped read.
- **The scoped read** binds every read to the tenant of the caller.
- **The catalogue check** comes first for every query that a user or the AI writes.

#### 1.3 The semantic layer

The semantic layer tells people and the AI what the data means. The AI uses it to choose tables, columns and metrics before it writes a query.

```mermaid
flowchart LR
    DBT[dbt models and<br/>schema.yml descriptions] -->|generate| CAT[(Catalogue<br/>silver + gold)]
    REG[Analytics registry<br/>registry.yaml] --> MET[(Predefined metrics<br/>passports)]
    CAT --> T1[list_tables<br/>describe_table]
    MET --> T2[list_metrics<br/>run_metric]
    CAT --> QC[Catalogue check]
    T1 --> AI[AI]
    T2 --> AI
    AI -->|SQL| QC
    QC --> SR[Scoped read]
```

The semantic layer has three parts. None of them exists yet in this form.

1. **The catalogue.** A script generates it from dbt (`manifest.json` and `schema.yml`). It lists the silver and gold tables, their columns, types and descriptions, and optional relationships such as `person_id -> persons`.
   - It does not show `insight_tenant_id`.
   - It does not show technical columns: `_airbyte_*`, `unique_key`, `_version`.
   - It does not show bronze.
   - The dbt descriptions are the documentation for the AI. Their quality sets the quality of the answers.
2. **Predefined metrics.** The analytics registry (`registry.yaml`, documented in `passports.md`) defines measures, formulas, units and notes. We write and review these metrics. The AI can run a metric by its key, without SQL.
3. **The catalogue check** (1.4). It checks every query that a user or the AI writes against the catalogue, before the scoped read runs it.

The AI gets tools on top of these parts:

- `list_tables` and `describe_table` read the catalogue;
- `list_metrics` and `run_metric` use the predefined metrics;
- `run_sql` sends SQL to the catalogue check and then to the scoped read.

**What exists today:**

- The analytics registry has about 118 measures. It stays as it is.
- insight-v3-core has datasets and a `MetricQuery` JSON: one table for each query, no joins, no tenant. Its future is an open question.
- The analytics MCP shows the schema through `system.tables` and `system.columns`, and its reader role can read bronze. This shows bronze, the tenant column and technical columns. The catalogue replaces it.

#### 1.4 The scoped read

`insight-clickhouse` has two ways to read ([#264](https://github.com/hello1101n/insight/pull/264)):

- `Client::scoped(&SecurityContext)`: a read of tenant data. The tenant comes only from the `SecurityContext` of the caller. A context with no tenant is refused.
- `system_query()`: writes, DDL, metadata probes and batch jobs over all tenants. A path that serves a request of a user must not use it.

```mermaid
flowchart TD
    AI[AI, MCP, SQL API,<br/>custom metric] -->|SQL text| CC{Catalogue check<br/>not built yet}
    CAT[(Catalogue<br/>silver + gold, from dbt)] --> CC
    CC -->|reject with reason| AI
    CC -->|pass| P
    OWN[Our code: predefined metrics,<br/>reports, drilldown] -->|SQL text| P[Parse<br/>sqlparser-rs]
    P -->|list every table read| L{Refuse what<br/>the filter cannot bind}
    L -->|refuse| ERR[Error]
    L -->|pass| SET[One additional_table_filters entry per table<br/>quota_key = tenant]
    SES[SecurityContext: tenant] --> SET
    SET --> CH[(ClickHouse filters each table,<br/>also inside views)]
```

1. **Parse.** The lib parses the statement and lists every table that it reads: `FROM`, `JOIN`, CTEs, subqueries and `IN (SELECT ...)`.
2. **Refuse.** The lib refuses what the server filter cannot bind:
   - table functions, except the ones that only generate rows (`numbers`, `zeros`, `values`, `generate_series`);
   - functions that read a dictionary or a Join table (`dict*`, `joinGet*`);
   - `IN <table>`;
   - inline settings, except tags and resource limits.
3. **Bind.** The lib sends the SQL text as it is, with one `additional_table_filters` entry for each table, `insight_tenant_id = '<tenant>'`. The tenant is also the `quota_key`.
4. **Run.** ClickHouse adds the filter to each table, also when the table is read through a view. A table without the tenant column fails the read.

**The catalogue check** is still to be built. It sits in front of the scoped read for SQL that a user or the AI writes. It refuses the query when:

- a table is not in the catalogue (bronze is not in the catalogue);
- a column does not exist;
- the query names `insight_tenant_id`;
- a function is not on the function allowlist.

**The function allowlist** fails closed: only listed functions run, and a new ClickHouse function stays blocked until we add it. Today the scoped read refuses `dict*` and `joinGet*` by name and lets every other scalar function run. That protects our own SQL, not SQL from users and the AI.

**A rejected query** returns a clear reason. The AI uses the reason to write a new query.

#### 1.5 Example

The AI writes:

```sql
SELECT p.department, count() AS commits
FROM silver.class_commits AS c
JOIN silver.persons AS p ON p.person_id = c.person_id
WHERE c.committed_at >= now() - INTERVAL 90 DAY
GROUP BY p.department
```

The scoped read sends the same text with these settings:

```text
additional_table_filters = {
  'silver.class_commits': 'insight_tenant_id = ''<tenant>''',
  'silver.persons':       'insight_tenant_id = ''<tenant>'''
}
quota_key = '<tenant>'
```

ClickHouse reads only the rows of `<tenant>` from both tables. The SQL cannot change these settings, because the lib refuses inline settings.

#### 1.6 Where the tenant comes from

Every tenant has its own Keycloak realm ([#4455](https://github.com/constructorfabric/insight/issues/4455)). The realm pins the tenant in each of its identity provider registrations. Insight does not trust a tenant from an outer identity provider. No request, query or tool argument can set the tenant.

```mermaid
flowchart LR
    subgraph KA[Keycloak realm acme]
        R1[GitHub registration<br/>pinned: tenant = acme]
        R2[Entra registration<br/>pinned: tenant = acme]
    end
    subgraph KG[Keycloak realm globex]
        R3[GitHub registration<br/>pinned: tenant = globex]
    end
    U1[User of acme] -->|acme.insight.example| R1
    U2[User of acme] -->|acme.insight.example| R2
    U3[User of globex] -->|globex.insight.example| R3
    R1 --> T1[Token: tenant = acme]
    R2 --> T1
    R3 --> T2[Token: tenant = globex]
```

- **One realm belongs to one tenant.** The realm holds only the identity provider registrations of that tenant. Each registration has a hardcoded mapper with the tenant id of the realm.
- **Every user who signs in through the realm gets that tenant.** The value comes from the Keycloak config, not from the user or the provider.
- **A tenant can have more than one identity provider.** All registrations of the tenant are in its realm, and the login page of the realm shows all of them.
- **The tenant never comes from the outer identity provider.** We cannot trust it. Keycloak ignores any tenant value that the provider sends.
- **The same provider can serve more than one tenant.** Each tenant registers it in its own realm, so the mapper values do not mix.
- **Users of different tenants are never in the same realm.** Keycloak keeps a user for each brokered sign-in and links accounts by e-mail. In one shared realm, one e-mail in two tenants becomes one Keycloak user, and each sign-in overwrites its tenant. A realm per tenant prevents this.
- **A CI guard checks the realms.** Each realm pins exactly one UUID tenant, and each of its registrations pins that same tenant.
- **The operator configures the realms through the `tenants:` chart value.** The Keycloak config Job renders them on each deploy. There is no API or UI for this.

After sign-in, Insight uses only the pinned tenant:

```mermaid
sequenceDiagram
    participant B as Browser (acme.insight.example)
    participant IDP as Outer identity provider
    participant KC as Keycloak (realm acme)
    participant GW as Gateway
    participant SVC as Analytics / v3-core
    participant SR as Scoped read
    participant CH as ClickHouse

    B->>KC: sign in at acme.insight.example
    KC->>IDP: authenticate the user
    IDP-->>KC: user identity (any tenant claim is ignored)
    KC-->>B: Keycloak token, tenant = acme pinned in the realm acme
    B->>GW: request with session cookie (bound to the host)
    GW->>SVC: request + tenant from the session
    SVC->>SR: SQL text + SecurityContext
    SR->>CH: SQL + a tenant filter for each table
    CH-->>SVC: rows of acme only
```

#### 1.7 Changes to the current paths

| Path | Change |
|---|---|
| analytics MCP `query_sql`, SQL API | Use the catalogue check and the scoped read. Bronze is no longer readable ([#4378](https://github.com/constructorfabric/insight/issues/4378)). |
| insight-v3-core metrics | Use the scoped read. Remove `SELECT ON *.*` ([#4379](https://github.com/constructorfabric/insight/issues/4379)). |
| connectors service reads | Done: ingestion intensity ([#337](https://github.com/hello1101n/insight/pull/337)), connector health ([#445](https://github.com/hello1101n/insight/pull/445)), schedules, suspensions and sync actions ([#446](https://github.com/hello1101n/insight/pull/446)) read the tenant of the caller. |
| custom metric SQL | Done: the scoped read ([#229](https://github.com/hello1101n/insight/pull/229), [#264](https://github.com/hello1101n/insight/pull/264)). Add the catalogue check. |
| predefined metrics (analytics registry) | Done: their own tenant filter, and the scoped read. |

### 2. Tenant registry

The registry is a top-level `tenants:` chart value: YAML in the values of the cluster ([#4384](https://github.com/constructorfabric/insight/issues/4384)). An operator with access to these values manages it. There is no admin UI above tenants.

- `tenants:` replaces `keycloakConfig.tenants`. It also holds the source type and the external-ID claim of each identity provider, so `authenticator.oidc.brokeredIdps` goes away. The chart refuses the old keys. Done ([#389](https://github.com/hello1101n/insight/pull/389)).
- Each tenant entry has:
  - the tenant UUID and a name;
  - its host and its Keycloak realm;
  - one or more identity providers, each with an alias, a source type and an external-ID claim;
  - `admins`: a list of `{idp: <alias>, externalId: <IdP subject>}`.
- An admin is named by the external ID, not by e-mail. The subject is stable. The operator gets it from the admin of the identity provider, for example the Entra object ID.

The seed Job gives each tenant its first admins. Done ([#391](https://github.com/hello1101n/insight/pull/391)):

- The chart renders the hook Job `<release>-identity-resolution-seed-admins` only when some tenant has `admins`. It runs on each install and upgrade.
- The Job runs `identity-resolution seed-admins --file <json>`. The file lists, for each tenant, its tenant UUID and its admins as source type and external ID.
- The source type of an admin is the `sourceType` of its identity provider, else `authenticator.oidc.sourceType`. The chart refuses an identity provider with `resolveBy: email`.
- For each admin, in its own tenant only, the Job:
  1. writes an ID binding in `persons` when the tenant has no ID binding for that account. The person is a UUIDv5, derived as at login (`login_bootstrap::derived_person_id`). The reason is `tenant-admin-seed`;
  2. resolves the person as `by-external-id` does;
  3. grants an active `admin` role in that tenant when the person has none.
- The Job never removes a binding or a role. An account that is already bound keeps its person, and that person gets the role. An account marked as not a person gets nothing, and the run fails.
- At sign-in, the authenticator finds the seeded person through `by-external-id`. No connector evidence and no change in `POST /internal/persons/provision` are needed. Provision accepts only the tenant of the token ([#4466](https://github.com/constructorfabric/insight/issues/4466)).
- `identityResolution.bootstrapAdminPersonId` and the bootstrap at migrate time are deleted. The chart and `compose-app-secrets.sh` refuse the key.
- Known gap: the Job writes no e-mail observation, because `admins` has no e-mail. A later directory sync can create a second person for the same admin. The login then finds that person, without the role, until the next upgrade runs the Job again.

The status and the settings of a tenant are also fields of its entry in `tenants:`, for example `suspended` and `settings`. There is no registry in a database ([#4390](https://github.com/constructorfabric/insight/issues/4390), [#4394](https://github.com/constructorfabric/insight/issues/4394)).

Once the registry exists, the chart copies of the tenant go away. Related: [#725](https://github.com/constructorfabric/insight/issues/725).

#### Remove the chart tenant

One chart value cannot serve many tenants. Each component that reads it needs a change:

| Component | What it does today | Change |
|---|---|---|
| Keycloak config job | Done ([#4455](https://github.com/constructorfabric/insight/issues/4455), [#389](https://github.com/hello1101n/insight/pull/389)). Renders one realm for each entry of `tenants:`, with the tenant of that entry pinned. Without the list, it applies one realm with `INSIGHT_TENANT_ID`. | Remove the single-realm path. |
| authenticator: sign-in | Done ([#292](https://github.com/hello1101n/insight/pull/292), [#295](https://github.com/hello1101n/insight/pull/295)). Takes the tenant only from the `tenant_id` claim of the id_token. The claim name is not configurable. It refuses a token with no tenant claim or a claim that is not a UUID. The chart no longer passes the tenant to it. | None. |
| authenticator: service tokens | The chart gives a service principal with no `tenants` list the chart tenant. | Make `tenants` required on each principal, or set it from the tenant create operation. |
| identity-resolution: login bootstrap | Done ([#4466](https://github.com/constructorfabric/insight/issues/4466)). Creates a person at the first sign-in when a connector already saw the account, in the tenant of the token. It refuses a nil tenant. A seeded admin does not need it. | None. |
| identity-resolution: bootstrap admin | The seed Job of section 2 seeds the `admins` of each tenant. | Done: `bootstrapAdminPersonId` is deleted ([#391](https://github.com/hello1101n/insight/pull/391)). | None. |
| field-value-map loader | Done ([#232](https://github.com/hello1101n/insight/pull/232)). Each bundle loads under its own tenant. | None. |
| identity-resolution: persons sync | Done ([#133](https://github.com/hello1101n/insight/pull/133)). Takes the tenants from the persons log and publishes each tenant to its own partition. | None. |
| identity-resolution: persons seed | Seeds the configured tenant only. Refuses when `persons` holds other tenants and none under the configured one, unless `--force` ([#183](https://github.com/hello1101n/insight/pull/183)). | Take the tenant as a parameter of the run, from the tenant create operation. |
| reconcile (`INSIGHT_TENANT_ID`) | The chart tenant overrides the tenant of every connector Secret and is part of the connection names. Reconcile stops when it is empty, and it deletes only the sources of this tenant ([#289](https://github.com/hello1101n/insight/pull/289)). | Take the tenant from each connector Secret. Remove the install-wide override. |

### 3. Sign-in and routing

**Every tenant has its own subdomain.** `acme.insight.example` belongs to one tenant, and the subdomain alone tells which tenant a visitor means. No e-mail domains are involved.

- **The sign-in page is per tenant.** It is the login page of the Keycloak realm of the tenant. It shows all identity providers of that tenant (for example GitHub, Entra, Google), and the user picks one. Keycloak serves each realm on the subdomain of its tenant. Done ([#4455](https://github.com/constructorfabric/insight/issues/4455)).
- **Keycloak is a broker.** It holds no passwords of its own, but it keeps a user for each brokered sign-in. The tenant in the token always comes from the mapper of the realm, never from what the provider sends.
- **One person in several tenants is two Keycloak users.** The same GitHub account signs in at `a.insight.example` and at `b.insight.example`. These are two realms, two Keycloak users, two sessions and two tokens, each with its own tenant. The tenant of each user does not change.
- **The host and the tenant must match.** The authenticator maps each host to the realm and the tenant of that host. It refuses a host that is not in the map, and a token whose tenant is not the tenant of the host. Done ([#4456](https://github.com/constructorfabric/insight/issues/4456)).
- **Each identity provider has its own source type.** A tenant with Entra and GitHub finds the same person through each of them. Keycloak puts the alias of the identity provider into the token, and the authenticator maps the alias to a source type and an external-ID claim. It refuses an alias that is not in the map ([#4457](https://github.com/constructorfabric/insight/issues/4457)). Done: `authenticator.oidc.brokeredIdps`, later part of `tenants:`.
- **DNS and TLS are set once per install, not per tenant.** A wildcard DNS record and a wildcard certificate (`*.insight.example`) cover all subdomains. A new tenant needs its realm and its redirect URIs in Keycloak.

### 4. Connectors and roles

The operator adds a tenant and its first admins to `tenants:` (section 2). The tenant admin, a person with the `admin` role in that tenant, configures the tenant in the portal.

- **Users come from the identity provider.** Insight does not create, invite or remove users. Only the first admins of a tenant are seeded from `tenants:`.
- **Connectors stay K8s Secrets.** The tenant admin adds, changes and removes the connectors of the tenant in the portal. The connectors service writes each connector Secret to the namespace `<release>-connector-secrets`, with a tenant label. Reconcile groups the Secrets by that label (`docs/components/backend/connectors/specs/management/SPEC.md`, [#4387](https://github.com/constructorfabric/insight/issues/4387)). Not built yet.
- Ingestion takes the tenant from each connector Secret, never from an install-wide setting.
- The reconcile job never takes over a source or connection of another tenant. Done ([#289](https://github.com/hello1101n/insight/pull/289)).
- All tenants share the bronze tables. An Airbyte Clear or Refresh of one connector must not remove the rows of other tenants.
- **Roles** are managed in Insight only where the identity provider cannot supply them. The tenant admin assigns them. Built-in roles, for example `admin`, have no tenant. Each custom role and each role assignment has a tenant ([#4381](https://github.com/constructorfabric/insight/issues/4381)).
- Connector health and similar views show the caller's tenant only. Done ([#445](https://github.com/hello1101n/insight/pull/445), [#446](https://github.com/hello1101n/insight/pull/446)).

### 5. Tenant lifecycle

- **Create:** the operator adds the entry of the tenant to `tenants:` and deploys. The Keycloak config Job renders the realm and its identity providers, and the seed Job seeds the admins. This is one operation that can be verified.
- **Suspend** ([#4390](https://github.com/constructorfabric/insight/issues/4390), [#468](https://github.com/hello1101n/insight/pull/468), open): the operator sets `suspended: true` in the entry of the tenant in `tenants:` and deploys. No other step is necessary.
  - The Keycloak realm of the tenant is disabled.
  - The authenticator refuses each path that signs in or accepts a token: login, callback, authz, API token, refresh, MCP and token-login.
  - When it starts, the authenticator revokes the sessions and the MCP grants of the tenant.
  - The schedules of the connectors of the tenant pause. Connectors refuse a manual sync.
  - A JWT that was issued before stays valid for 5 minutes or less. An MCP token stays valid for 10 minutes or less.
  - Reconcile pauses only for the tenant of the install, until [#4385](https://github.com/constructorfabric/insight/issues/4385).
  - The sweep of reconcile skips the connectors of a suspended tenant and records no history for them ([#487](https://github.com/hello1101n/insight/pull/487), open).
  - The authenticator and connectors restart on their own. The authenticator Deployment has the annotation `checksum/hosts`. Connectors get the list of suspended tenants in their ConfigMap and restart on `checksum/config`.
- **Delete** ([#4390](https://github.com/constructorfabric/insight/issues/4390), [#487](https://github.com/hello1101n/insight/pull/487), open): the target is to remove the data of the tenant in each store, its connectors and their Airbyte and Argo objects, and its Keycloak realm. The operation can be verified and gives a report.
  - A catalogue lists the stores that hold tenant data: `src/ingestion/config/tenant-stores.yaml`, with a CI guard ([#461](https://github.com/hello1101n/insight/pull/461), open).
  - A chart hook Job deletes the rows of the tenant in the ClickHouse and MariaDB stores of the catalogue. The values are `tenantDelete.tenantId` and `tenantDelete.apply`.
  - The Job does a dry run by default and reports the number of rows in each store. With `apply`, it deletes the rows and reports the number of deleted rows.
  - Before you set `apply`, wait until the running syncs of the tenant end.
  - After the delete, the Job counts the rows of the tenant in each table again and deletes rows that arrived late. The Job fails if a row of the tenant stays.
  - The Job refuses an unknown tenant and a tenant that is not suspended.
  - The Job refuses an install with more than one tenant until insight-v3-core has a tenant model ([#4379](https://github.com/constructorfabric/insight/issues/4379)).
  - The Job keeps each relation that has no tenant column, for example in `insight_v3`. The report names these relations under "Kept". They do not stop the delete.
  - The Job drops `dbt_test__audit` whole. The next data quality run fills it again.
  - The Job never changes built-in rows (NULL tenant) or rows of the install.
  - Not done yet: the Keycloak realm, the Airbyte objects, the CronWorkflows and Redis. This work comes after [#4385](https://github.com/constructorfabric/insight/issues/4385) and [#4395](https://github.com/constructorfabric/insight/issues/4395).
- There is no export of the data of a tenant. GDPR requests are a separate task, not planned.

### 6. Operations

- **No tenant, no access.** Without a tenant there is no sign-in, so no connectors and no work that could write a record without a tenant. A request, job or record that reaches the system with an empty tenant is a fatal error, never something to fall back from.
- **Quotas and limits per tenant** ([#4391](https://github.com/constructorfabric/insight/issues/4391)). All tenants share the ClickHouse user of each service, so the scoped read sets the tenant as the quota key. Done.
  - A ClickHouse quota is keyed by the quota key and the user (`KEYED BY client_key, user_name`). A request over the quota gets 429 with `Retry-After`. PR to come.
  - The gateway limits the API rate of each tenant ([#471](https://github.com/hello1101n/insight/pull/471), open):
    - The key is the tenant that the token exchange verified.
    - One value applies to all tenants: 100 requests per second, burst 200. There is no override for one tenant. The value 0 turns the limit off.
    - Each gateway pod has its own limit. The cap for the install is the number of replicas multiplied by the rate.
    - A request with no verified tenant has no tenant limit. Examples are an MCP OAuth bearer, an instance token, `/auth` and the SPA.
    - A refused request gets 429 with the canonical code `resource_exhausted` and `Retry-After: 1`. A refused token exchange, for example for a suspended tenant, does not count.
    - If the limiter fails, the gateway logs the error and lets the request pass.
  - Later, when ingestion serves many tenants ([#4385](https://github.com/constructorfabric/insight/issues/4385)): an Argo semaphore for each tenant, dbt locks for each tenant, and limits on connectors.
- **Tenant in metrics, logs and alerts** ([#4392](https://github.com/constructorfabric/insight/issues/4392)):
  - The counter `http.server.tenant.requests` (Prometheus `http_server_tenant_requests_total`) has the labels `insight_tenant_id` and `http_response_status_class`. Anonymous requests are not counted. The latency histogram has no tenant label: tenant, route and buckets together pass the limit of 2000 series of the OTel SDK ([#462](https://github.com/hello1101n/insight/pull/462), open).
  - The access log of the gateway has `host` and `tenant_id`. The authenticator returns `X-Gateway-Tenant` ([#462](https://github.com/hello1101n/insight/pull/462), open).
  - Background log lines name the tenant in the field `tenant_id` ([#472](https://github.com/hello1101n/insight/pull/472), open):
    - Rust services put it in the `log_ctx` span.
    - Python code puts it in `fields.tenant_id`.
    - Reconcile puts it in a top-level field.
    - Ingestion pods have the pod label `insight.cyberfabric.com/tenant`, which becomes the Loki stream label `tenant_id`. Airbyte connector pods have no tenant label yet.
  - A data quality finding is for one check and one tenant. Each check gives a finding for each known tenant: the tenant of the install and each `tenantId` in `tenants:`. A tenant with no failed rows gets a pass finding, so its alert clears ([#472](https://github.com/hello1101n/insight/pull/472), open).
  - The dashboards of the services have a `tenant` variable. Its values come from `http_server_tenant_requests_total` ([#472](https://github.com/hello1101n/insight/pull/472), open).
  - The alerts for stale and failed connector syncs fire for each tenant ([#460](https://github.com/hello1101n/insight/pull/460), open).
- **Audit** ([#4393](https://github.com/constructorfabric/insight/issues/4393), [#469](https://github.com/hello1101n/insight/pull/469), [#473](https://github.com/hello1101n/insight/pull/473), open): admin actions go out as events to the Redpanda topic `insight.audit.events` only. There is no consumer, no store and no read API yet.
  - Each event has the envelope `insight.audit.event.v1`. Its fields are `event_id` (UUIDv7), `timestamp`, `tenant_id`, `service`, `category`, `action`, `outcome`, `actor`, `impersonator`, `target`, `request_id` and `details`.
  - Four services send events: the authenticator, identity-resolution, connectors and analytics. Each takes the tenant from the security context.
  - `tenant_id` is required and is never the nil UUID. The message key is `tenant_id`.
  - The library refuses an event with no tenant and counts it in `insight_audit_dropped_total` with `reason="missing_tenant"`.
  - Two events have no tenant: a sign-in on an unknown host, and a token sign-in with a token that does not resolve. These events go to the structured log only.
  - A back-channel logout sends one `back_channel_logout` event for each tenant that lost a session. The tenant comes from the revoked sessions, and `details.revoked` counts the sessions of that tenant only. When no session is revoked, only an issuer that is bound to a tenant sends an event, with `revoked` 0.
  - In a view-as session, `actor` is the person that the session acts as. `impersonator` is the real admin. This applies also to the `login` event.
  - In a view-as session, the gateway JWT has the RFC 8693 claim `act` with `{"sub": "<real person id>"}`. Services fill `impersonator` from it. A token with no `act` claim stays valid.
  - MCP access tokens do not have the `act` claim. An event from an MCP request has `impersonator: null`, also in a view-as session.
  - For a service caller, `actor.id` is the UUID of the service subject. The `service_token_issued` event puts the name of the service there.
  - The umbrella values `audit.topicRetentionMs` (default 1 day) and `audit.topicReplicationFactor` (default 1) apply only when the topic is created.
  - If the producer cannot create the topic at start-up, it logs the error and sends the events. A broker with auto-create then uses its own defaults. Examine the topic after the first deploy.
  - The category `admin` has 25 actions. They cover roles, visibility and identity bindings in identity-resolution, schedules and syncs in connectors, and metrics and AI settings in analytics.
  - A service sends an `admin` event only when the action succeeds. A successful action that changes nothing also sends an event.
  - The catalogue of actions is in `docs/components/backend/audit/AUDIT-EVENTS.md`, which comes with the PR.
- **Settings for each tenant** ([#4394](https://github.com/constructorfabric/insight/issues/4394), [#481](https://github.com/hello1101n/insight/pull/481), open):
  - `tenants[].settings` accepts only these keys. The schema definition `tenantSettings` holds this list.
    - For analytics: `metricCatalog.tenantMetricsEnabled`, `aiAssist.enabled` and `aiAssist.adminOnly`.
    - For the frontend: `frontend.nav.hide` and `frontend.nav.planned`.
  - For an analytics key, the install value under `analytics` is the default. The value in the entry of the tenant overrides it. A tenant can turn on AI when the install default is off.
  - On the `autoGenerate` path of the chart, analytics does not restart on a change of `tenants[].settings`. The new settings take effect at the next restart of analytics.
  - A frontend key replaces the install list `frontend.nav` for the tenant. If the key is not set, the tenant gets the install list. An empty list is a value. These keys change only what the portal shows; the API does its own authorization.
  - `tenants[].displayName` is the title of the browser tab for the tenant. If it is not set, the title is "Insight".
  - The frontend keys and the display name are in the host map of the authenticator, not in the analytics settings. `/auth/me` returns `tenant_display_name` and `tenant_settings.frontend` for the tenant of the session only. The authenticator finds them by the tenant of the session, not by the host.
  - `/config.js` gives the install defaults on each host.
  - The AI model and the AI keys belong to the install. There is no AI billing or usage record for each tenant.
  - `values.schema.json` closes each entry of `tenants:` (`additionalProperties: false`). The chart refuses an unknown key.

## Not now

Each of these is a separate task, picked up once there is an explicit requirement:

- **An admin UI above tenants.** For now, access to the cluster values is that role.
- **More for the tenant admin.** Connector management in the portal is specified (section 4). These parts are later:
  - encryption of the connector secrets beyond K8s Secrets;
  - restricted egress for connectors, because they run inside the cluster against URLs that the tenant admin types in (SSRF);
  - a store and a read API for the audit events (section 6).
- **Export of the data of a tenant**, and GDPR requests.
- **AI billing for each tenant.**
- **A tenant hierarchy:** a main tenant with subtenants, and their subtenants. An organization with departments is one tenant. Departments are data inside that tenant.
- **Users kept by Insight itself**, for a small organization without an identity provider of its own.
- **Cells:** groups of 5 to 10 tenants, each group with its own ClickHouse and services, behind a router. The subdomain makes the routing simple. The first install is one cell.

## Rejected options for data isolation

| Option | Reason |
|---|---|
| A tenant filter in application code only | SQL that users and the AI write does not pass through it. |
| A ClickHouse row policy keyed on a custom setting | The SQL text can change the setting. The scoped read uses a setting too, but it refuses every inline setting that can change the filter. |
| One ClickHouse user per tenant | It needs too many connections. |
| One ClickHouse database and role per tenant | It needs about 480 tables per tenant and one dbt run per tenant. The role in each request is a fragile point. |
| A new query language | It costs too much, and AI questions need more than a simple language gives. |
| A compiler that rewrites every table into a subquery with the tenant filter | The server filter (`additional_table_filters`) does the same without printing new SQL, and it also applies inside views. |

## Open questions

- How are connector secrets encrypted beyond K8s Secrets, so that tenant isolation also holds for them?
- How do roles or groups from an identity provider map to Insight roles?
- Function allowlist: which functions go on it? A test on real AI queries shows how much the parser and the list block. Does the allowlist go into the scoped read too, or only into the catalogue check?
- insight-v3-core: it keeps its own `MetricQuery` compiler and moves to the scoped read. Does it also need the catalogue?
- Relationships for the catalogue: do they come from dbt tests and meta, or from a separate file?
- **Org chart and the AI.** The AI knows nothing about the org chart:
  - Access: can a manager see only their own subtree inside the tenant? If yes, the scoped read needs a second filter from the session, and tables without a person key need a rule.
  - Answers: the catalogue must describe the org tables, and the AI must know the position of the user in the org chart.

## Order

1. Data isolation (block 1) comes before a second tenant exists in an install. The tenant column and the scoped read are done. Next: the scoped read for the paths in 1.7, the catalogue check, and the tenant-first sort key for silver.
2. The registry and sign-in (blocks 2–3) can run in parallel with it. They touch the authenticator, identity and Keycloak, not dbt or the warehouse. Realm, host and source type per tenant are done. The `tenants:` value is done. The seed Job for the admins is done.
3. Connectors and roles per tenant (block 4) come after the registry and sign-in.
4. Lifecycle and operations (blocks 5–6) come last.
