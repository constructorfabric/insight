---
status: proposed
date: 2026-12-08
---

# Connector management in the portal

EPIC: constructorfabric/insight#4387.

## 1. Goal

A tenant admin adds, configures and removes the connectors of their tenant in the portal. No cluster access is needed.

- The admin picks a connector from a fixed catalog. Insight ships every connector; the admin only chooses which to use.
- The admin enters the connector's settings (base URL, organization, start date) and its credentials.
- A credential can be written and replaced, but never read back.
- A tenant admin never sees or changes the connectors of another tenant.

There is no credstore in version 1. Connector settings and credentials stay in Kubernetes Secrets, as today.

## 2. Terms

| Term | Meaning |
|---|---|
| Connector | A data source type that Insight ships, for example `jira`. Defined by `descriptor.yaml` and its config spec |
| Catalog | The list of all connectors with their fields, built from the descriptors and specs |
| Instance | One configured source of one connector in one tenant, for example `jira / jira-main`. Key: (tenant, connector, `source_id`) |
| `source_id` | The instance name inside the tenant. It cannot change after create: it is stored in every bronze row as `insight_source_id` |
| Field | One config value of an instance. A **secret field** has `airbyte_secret: true` in the spec; all others are **plain fields** |
| Connector Secret | The Kubernetes Secret that holds all fields of one instance |
| Reconcile | The loop that runs every 15 minutes. It turns connector Secrets into Airbyte sources, connections and sync CronWorkflows |
| Tenant admin | A person with the admin role in a tenant |

## 3. Components

```mermaid
flowchart LR
    subgraph browser[Browser]
        UI[Portal<br/>Manage / Connectors]
    end

    subgraph app[Namespace: app]
        GW[Gateway]
        CS[connectors service]
        IR[identity-resolution]
        RC[Reconcile<br/>CronWorkflow, every 15 min]
        DB[(MariaDB<br/>connectors)]
    end

    subgraph sec[Namespace: connector-secrets]
        S1[[Secret<br/>tenant A / jira-main]]
        S2[[Secret<br/>tenant B / github-main]]
    end

    subgraph ab[Airbyte]
        AB[Airbyte API]
        PG[(Airbyte Postgres)]
    end

    UI -->|/api/connectors| GW --> CS
    CS -->|is admin?| IR
    CS -->|create / patch / delete| sec
    CS -->|schedules, history| DB
    RC -->|get / list| sec
    RC -->|sources, connections| AB --> PG
    RC -->|sync CronWorkflows| app
```

| Component | Role in connector management |
|---|---|
| Portal | Catalog picker, instance form, edit and delete. Admin only |
| connectors service | Owns the catalog API and the instance API. The only writer of connector Secrets |
| Connector Secret | The store of one instance: plain and secret fields, tenant label, `managed-by` label |
| Reconcile | Reads connector Secrets, provisions Airbyte objects and sync jobs. Same Secret contract, but the tenant comes from each Secret (section 5.4) |
| Airbyte | Gets the merged config from reconcile and keeps a copy in its Postgres |

## 4. Catalog

A generator reads every `descriptor.yaml` and its config spec (`connector.yaml` for nocode connectors, `spec.json` for CDK connectors). It writes `connector-catalog.json` into the connectors service image at build time.

Each connector entry holds:

- `name`, area, title, link to its README, default schedule;
- `fields[]`: `key`, `title`, `description`, `type` (`string`, `integer`, `boolean`, `array`), `items` (`string` or `integer`, for an `array`), `required`, `secret`, `default`, `order`, `format` / `pattern`;
- `ui_supported`: `false` when the portal cannot draw the form. Such a connector is shown, but only an operator can add it.

An entry has no `version`. The release workflow bumps the descriptor version on main and does not regenerate the catalog.

The generator leaves out the fields that reconcile adds by itself: `insight_tenant_id`, `insight_source_id` and the git-proxy fields.

An `array` field is a list of strings or integers, for example the organizations of a GitHub instance. The Secret stores it as a JSON array string (`'["example-org"]'`), as reconcile reads it today. The portal shows it as a list input.

`ui_supported` is `false` when the spec uses `oneOf`, nested objects or arrays of objects, when the connector borrows another connector's Secret (`secret.from_connector`), or when it has `settings.fields`. It is also `false` when the spec uses a keyword that the generator does not map, for example `enum` or `if`. Keywords that only document a value, for example `examples` or `minLength`, do not change it.

All connectors are offered on every install. `mock` is shown only when a dev flag is on.

## 5. Storage

### 5.1 Why Kubernetes Secrets

| Option | Verdict |
|---|---|
| Kubernetes Secret written by the connectors service | **Chosen.** Reconcile already reads this contract. No new store, no new key |
| MariaDB rows encrypted with an app key | Later. Reconcile is shell code and would need DB access and the key. It adds little, because Airbyte keeps the config in plain text anyway |
| Write the config straight to Airbyte | No. Reconcile owns every Airbyte source and overwrites it from the Secret |

The service reaches the store through one interface (`ConnectorStore`: list, get, create, update, delete). A credstore can replace the Kubernetes backend later without a change to the API or the portal.

### 5.2 The connector Secret

```mermaid
classDiagram
    class ConnectorSecret {
        name = insight-c-TENANT-CONNECTOR-SOURCE_ID
        namespace = RELEASE-connector-secrets
        label part-of: insight
        label tenant: TENANT_UUID
        label managed-by: connectors-api
        annotation connector: CONNECTOR
        annotation source-id: SOURCE_ID
        annotation display-name
        annotation updated-by: PERSON_ID
        annotation updated-at
        data: plain fields + secret fields
    }
    class CatalogEntry {
        name
        fields[]
        ui_supported
    }
    class Field {
        key
        type
        required
        secret
    }
    CatalogEntry "1" --> "*" Field
    ConnectorSecret ..> CatalogEntry : connector
```

- The tenant is in the name and in a label, so two tenants never collide.
- `resourceVersion` of the Secret is the instance revision and the API `ETag`.

### 5.3 Own namespace

Kubernetes RBAC cannot limit Secret access by name prefix or label, and a `patch` returns the whole object. In the app namespace the connectors service could read every Secret: database passwords, the OIDC client secret, the signing key.

So connector Secrets live in their own namespace, `<release>-connector-secrets`. The pattern is the same as for the Airbyte auth Secret today: a Role in that namespace and a RoleBinding to a ServiceAccount of the app namespace.

| ServiceAccount | Secrets in `connector-secrets` | Secrets in the app namespace |
|---|---|---|
| connectors service | get, list, watch, create, update, patch, delete | none (only the Airbyte reader Secret, as today) |
| reconcile | get, list, delete (only a Secret with the deleting mark, after its purge, section 7.3) | as today |

### 5.4 Reconcile with many tenants

One namespace holds the connector Secrets of all tenants. Reconcile does not take the tenant from `INSIGHT_TENANT_ID`. In each tick it:

1. Lists all connector Secrets and groups them by the tenant label. It refuses a Secret with no tenant label. Exception: until step 4 of the migration (section 9), a legacy Secret in the app namespace takes the tenant from `INSIGHT_TENANT_ID`.
2. Plans each tenant separately: desired instances of the tenant against the Airbyte sources whose `insight_tenant_id` is that tenant.
3. Names each object with one rule (section 5.5).
4. Prunes only inside the tenant: it deletes a source, a connection or a CronWorkflow only when its tenant label or `insight_tenant_id` is that tenant. A delete by name checks the tenant label first.

A failure in one tenant does not stop the other tenants. #4385 makes these changes.

### 5.5 Object names

One rule names the Airbyte source, the Airbyte connection and the sync CronWorkflow of an instance:

- `key` = the first 10 hex characters of SHA-256 of `<tenant>/<connector>/<source_id>`.
- Airbyte source: `<connector>-<key>`. Connection: `<connector>-<key>-conn`. CronWorkflow: `<connector>-<key>-sync`.
- The full tenant, connector and `source_id` are in the source config (`insight_tenant_id`, `insight_source_id`, as today) and in the CronWorkflow labels. A label value can have 63 characters, so a tenant UUID fits.
- Airbyte tags do not carry them: Airbyte limits a tag name to 30 characters (`reconcile.sh:1383`), and a tenant UUID has 36. The tags stay as today: `insight` and `cfg-hash:<12 hex>`.
- A reader finds an instance by the source config or the labels, not by parsing the name.

The longest connector name gives a CronWorkflow name far below the Argo limit of 52 characters. So the length of `source_id` does not change the name length. The prefix rule of today (`jira-main` and `main` give one name) goes away. Reconcile still checks that no two instances of a tenant get one name, and refuses the second one.

Change from today's names:

- Today the source and connection names hold the `source_id` and the full tenant (`connector-naming.sh:70`). The CronWorkflow name holds the `source_id` label and 8 characters of the tenant (`argo.sh:34`).
- Reconcile finds an existing source and connection by the new name, else by today's name. When it finds today's name, it renames the object in place. The object keeps its id and its sync state.
- Reconcile adds today's CronWorkflow name shape to `_argo_superseded_names` (`argo.sh:124`). It then deletes the old CronWorkflow when it applies the new one. Without this, each instance has two sync jobs.

Readers that build names today, and change to this rule:

| Reader | What it builds |
|---|---|
| `reconcile-connectors/lib/connector-naming.sh:70` | source and connection names |
| `reconcile-connectors/lib/argo.sh:60` | CronWorkflow name |
| `src/ingestion/run-sync.sh:81` | connection name for a manual run |
| connectors `domain/connector_schedules/instance.rs:51` | CronWorkflow name |
| connectors `domain/sync_actions.rs:178` | connection name |
| connectors `domain/run_history/observer.rs:282` | name prefix to match a connection |

The rule has two copies, Bash and Rust. One file of shared test vectors keeps them equal: `src/ingestion/reconcile-connectors/testdata/object-names.json`, with tenant, connector and `source_id` as input and the three names as output. A Bash test and a Rust test read the same file. A change to one copy fails the test of the other copy.

## 6. API

All routes are under `/api/connectors/v1`. Admin only. The tenant always comes from the caller's token, never from the path, the query or the body.

| Method and path | Does |
|---|---|
| `GET /connector-catalog` | The catalog |
| `GET /connectors` | Instances of the caller's tenant, with their state |
| `GET /connectors/{connector}/{source_id}` | One instance |
| `POST /connectors` | Create: `{connector, source_id?, display_name, fields}` |
| `PATCH /connectors/{connector}/{source_id}` | Change fields. Needs `If-Match` |
| `DELETE /connectors/{connector}/{source_id}` | Delete. Needs `If-Match` |

Rules:

- A response shows a plain field with its value and a secret field only as `set: true` or `set: false`.
- A secret value never appears in a response or in a log line. Logs carry field keys only.
- `PATCH` is a merge patch. For a secret field: absent means keep, a string means replace, `null` means clear (optional fields only).
- `source_id` is optional on create. The default is `<connector>-<slug of display_name>`. It must be a valid label value: DNS-1123 label, 63 characters or fewer, because labels carry it (section 5.5). It must be unique in the tenant across all connectors (else 409).
- The API computes the object names with the rule of section 5.5, from the same shared definition as reconcile. It refuses a `source_id` whose name is already in use in the tenant. So the API never accepts an instance that reconcile cannot schedule.
- A tenant has at most 20 instances in version 1. The same limit applies to every tenant. `POST` above the limit answers 409. A configurable limit for each tenant is #4391.
- Validation before a write: only fields from the catalog; required fields present; types, `pattern` and `format` correct.
- The catalog marks each field that names a network address: `network: url` or `network: host`. The descriptor lists these fields (`egress_fields`). The generator fails when a field key ends in `_url`, `_host` or `_server`, or has `format: uri`, and the descriptor does not list it. Fields that reconcile injects are not in the catalog.
- On write the API checks a `network` field by its text only, as git-cli-proxy does (`engine/url.rs`): `https` for a URL, no IP literal in a private, loopback or link-local range, no host without a dot, no cluster-internal suffix. The API does no DNS lookup.
- This check only gives the admin an early error. It does not stop DNS rebinding: a public name can resolve to an internal address at sync time. The real control is the egress NetworkPolicy of #4388. A hosted tenant does not add connectors before #4388 is done.
- An instance of another tenant answers 404, the same as a missing one.
- An instance in Deleting answers 409 to `PATCH` and `DELETE` (section 7.2).

## 7. Flows

### 7.1 Add a connector

```mermaid
sequenceDiagram
    actor A as Tenant admin
    participant P as Portal
    participant C as connectors service
    participant K as connector-secrets
    participant R as Reconcile
    participant AB as Airbyte

    A->>P: Add connector
    P->>C: GET /connector-catalog
    C-->>P: connectors and fields
    A->>P: pick jira, fill in the form
    P->>C: POST /connectors
    C->>C: tenant from token, check admin, validate fields and URLs
    C->>K: create Secret (tenant in name and label)
    C-->>P: 201, state Pending
    Note over R: next tick, at most 15 min
    R->>K: list Secrets
    R->>AB: create source and connection
    R->>R: create sync CronWorkflow
    R-->>C: connector.configured event
    P->>C: GET /connectors
    C-->>P: state Configured
```

### 7.2 Change and delete

- **Change:** the portal shows the plain fields and "set" for each secret field. The admin edits plain fields and can replace or clear a secret. The service patches the Secret. Reconcile sees a new config hash on its next tick and updates the Airbyte source.
- **Delete:** the portal asks for confirmation: "Syncs stop. The data of this connector is deleted." The service does not delete the Secret. It keeps the Secret as a tombstone:
  - it adds the label `insight.cyberfabric.com/deleting: "true"` and the annotation `deleting-since`;
  - it removes the secret fields from the Secret data, so the credentials go at once. The plain fields stay.

  The tombstone is the record of the state Deleting. The service shows the instance as Deleting. While the tombstone exists, the service answers 409 to a `PATCH` or a `DELETE` of the instance and to a new instance with the same `source_id`. So no write puts credentials back into the tombstone. Then reconcile does the rest:
  1. On its next tick it treats the tombstone as a removed instance: it deletes the source, the connection and the sync CronWorkflow.
  2. It submits the purge Workflow of the instance (section 7.3). The Workflow name comes from the instance key, so a second submit finds the first one.
  3. When the purge Workflow succeeds, reconcile deletes the tombstone. When it fails, the tombstone stays, and the next tick submits the purge again.
- **Stop without delete:** to keep the data, the admin pauses the instance. Pause exists today.

### 7.3 Lifetime of the data of a deleted instance

The data of an instance lives while the instance exists. A delete removes it:

`source_id` alone does not identify an instance in a tenant. Legacy instances of different connectors share the `source_id` `main` (`extract_secret_loop.py:33`). So the purge always filters on the connector too.

- **Scope.** The purge touches only the relations of the connector: its bronze database (`connection.namespace` of the descriptor) and the dbt models in the `dbt_select` of the connector, with their staging models. It never scans the whole catalog.
- **Filter in connector relations.** The bronze database and the staging models of the connector hold only that connector. There the purge deletes the rows with the `insight_tenant_id` and `insight_source_id` of the instance.
- **Filter in shared relations.** A shared silver or gold relation holds rows of several connectors. There the purge deletes by tenant, `insight_source_id` and connector. The relation declares its connector column in `schema.yml` (`meta.connector_column`, for example `data_source`). The purge filters only a relation that declares it.
- **Rebuild.** A relation in scope without `insight_source_id`, or a shared relation without a declared connector column, is not filtered. It aggregates rows of several sources, for example `gold/git_commit_file_line_totals`. After the deletes, the purge rebuilds these relations with a dbt `--full-refresh`. A full refresh has no tenant filter, so it rebuilds every tenant, as a major connector bump does (#4385).
- **Identity.** The purge deletes the identity evidence of the instance, by tenant, connector and `source_id`.
- **New instances.** The API makes `source_id` unique in the tenant across all connectors. A new instance never shares a `source_id` with another connector. The connector filter is still needed for legacy instances.
- Gold shows the rows until the purge ends. After the purge and the rebuild, no metric uses them.
- The purge runs after reconcile removes the connection, under the same dbt mutexes as the transforms. It writes a report: each relation, filtered or rebuilt, with the deleted row count.
- The rows of other tenants, other connectors and other instances do not change. A two-tenant test with two connectors that both have `source_id` `main` proves it.
- Tenant delete (#4390) uses the same purge with no `insight_source_id` filter.

### 7.4 Instance state

```mermaid
stateDiagram-v2
    [*] --> Pending: POST
    Pending --> Configured: reconcile provisioned it
    Pending --> Failing: reconcile refused the config
    Configured --> Failing: sync or provisioning failed
    Failing --> Configured: next sync succeeded
    Configured --> Pending: PATCH
    Failing --> Pending: PATCH
    Pending --> Deleting: DELETE
    Configured --> Deleting: DELETE
    Failing --> Deleting: DELETE
    Deleting --> [*]: purge done
```

Deleting comes from the tombstone Secret (section 7.2). The other states come from the connector-health data that reconcile and the sync runs write. The service does not store a state of its own.

## 8. First tenant admin on a clean install

On a clean install there are no persons. A login with no person is refused, and persons come only from connector data. Nobody can sign in, so nobody can add the first connector.

The fix: the tenant list (#4384) holds the first admin of each tenant as an IdP identity: IdP source type and a verified e-mail or the IdP subject id. On the first login of that identity, identity-resolution creates the person and grants the admin role in that tenant, once.

The rule is a branch of the existing `POST /internal/persons/provision`. This endpoint creates a person at login today, but only from connector evidence:

- **Tenant check.** The endpoint accepts only the tenant of the token (#4466). With the tenant list, the tenant must also be an active tenant in the list.
- **New branch.** When no person has the IdP identity, the endpoint first compares the identity with the first admin of the tenant. On a match it creates the person and the admin role, with no connector evidence.
- **Other identities.** With no match, the endpoint continues as today: connector evidence, else 404.

```mermaid
sequenceDiagram
    actor U as First admin
    participant KC as Keycloak broker
    participant AU as authenticator
    participant IR as identity-resolution

    U->>KC: sign in
    KC-->>AU: token (tenant, verified e-mail, subject)
    AU->>IR: resolve person
    IR-->>AU: not found
    AU->>IR: provision
    IR->>IR: identity = tenant's first admin?
    alt matches
        IR->>IR: create person, UUIDv5(tenant, IdP, subject)
        IR->>IR: grant admin in this tenant, audit "bootstrap"
        IR-->>AU: person
        AU-->>U: session with admin role
    else no match
        IR-->>AU: 404
        AU-->>U: access denied
    end
```

- Every other unknown login is still refused.
- The match uses only claims that the IdP verifies. The tenant comes from the token, never from the e-mail domain.
- The branch also writes an e-mail observation of the person (`persons` row with `value_type = 'email'`), with the verified e-mail from the token.
- The persons seed links a roster account to a person through the latest e-mail observation (`latest_email_to_person`, `seed_repo.rs:157`). With the observation from the branch, the directory connector account of the first admin links to this person. Without it, the seed creates a second person.
- `bootstrapAdminPersonId` is deleted.

## 9. Migration of operator-made Secrets

Today an operator creates `insight-<connector>-<source_id>` in the app namespace, with no tenant label. Reconcile deletes the Airbyte source of an instance when it finds no Secret for it. So at each step, reconcile must find a Secret for every instance. Do the cutover in this order:

1. Write a new Secret in `connector-secrets` for each legacy Secret: same connector, `source_id` and data, plus the tenant label.
2. Deploy reconcile that reads both namespaces. When both have a Secret for one (tenant, connector, `source_id`), reconcile uses the new Secret. A legacy Secret has no tenant label, so it takes the tenant from `INSIGHT_TENANT_ID`.
3. Remove the sealed legacy Secrets from gitops. Then delete the SealedSecret objects and the legacy Secrets.
4. Deploy reconcile that reads only `connector-secrets`. From this step every Secret needs a tenant label, and reconcile stops reading `INSIGHT_TENANT_ID`.

Do not delete a legacy Secret or its SealedSecret before step 2. The sealed-secrets controller makes the SealedSecret the owner of its Secret. A delete of the SealedSecret also deletes the Secret, and a reconcile that reads only the app namespace then deletes the source.

The same connector, `source_id` and tenant give the same config hash. Reconcile renames the source, the connection and the CronWorkflow to the names of section 5.5 and keeps the sync state. Until step 4 the portal shows a legacy instance as read-only.

## 10. Security

| Threat | Control |
|---|---|
| Tenant A reads or changes tenant B's connectors | Tenant from the token only; tenant in the Secret name and label; 404 for another tenant's instance; two-tenant tests |
| A credential leaks through the API or the logs | Secret fields are write-only; logs carry keys only |
| The connectors service reads platform secrets | Own namespace; no Secret access in the app namespace |
| A tenant points a connector at an internal address (SSRF) | Egress NetworkPolicy for connector pods (#4388) is the control. The text check on write only gives an early error |
| A non-admin manages connectors | Admin role checked on every route; the portal hides the actions |

Credentials are stored as plain Kubernetes Secrets in etcd and as config in Airbyte's Postgres, the same as today. The operator turns on etcd encryption at rest on a hosted cluster.

## 11. Not in version 1

- Test connection before save. It needs #4388 first; without it the check is an SSRF probe.
- Apply now. A new instance shows Pending until the next reconcile tick.
- Settings fields (HubSpot property selection) and connectors that borrow another connector's Secret.
- A credstore or per-tenant encryption keys.
- Durable audit (#4393), a configurable instance limit for each tenant (#4391), tenant delete (#4390).

## 12. Work items

| Order | Issue | What |
|---|---|---|
| 1 | #4386, #4438, #4385 | Tenant correctness in the connectors service and reconcile |
| 2 | #4384, #4449 | Tenant list with the first admin; first admin signs in on a clean install |
| 3 | #4447, #4448, #4450 | Catalog; own namespace; instance API |
| 4 | #4452 | Portal screens |
| 5 | #4451, #4453 | Migration of operator-made Secrets; delete the data of a deleted instance |
| 6 | #4388 | Egress limits for connector pods |
