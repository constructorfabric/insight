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
| `source_id` | The id of the instance inside the tenant. The API generates it on create. It cannot change after create: it is stored in every bronze row as `insight_source_id` |
| Field | One config value of an instance. A **secret field** has `airbyte_secret: true` in the spec; all others are **plain fields** |
| Connector Secret | The Kubernetes Secret that holds all fields of one instance |
| Bundled connector | A connector that needs no Secret of its own. It uses the Secret of its **main connector** and comes with each instance of it, for example `github-directory` with `github` (section 4) |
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
    CS -->|reconcile run for one instance| RC
    CS -->|schedules, history| DB
    RC -->|get / list| sec
    RC -->|sources, connections| AB --> PG
    RC -->|sync CronWorkflows| app
```

| Component | Role in connector management |
|---|---|
| Portal | Catalog picker, instance form, edit and delete. Admin only |
| connectors service | Owns the catalog API and the instance API. The only writer of connector Secrets. Starts a reconcile run for an instance after each write |
| Connector Secret | The store of one instance: plain and secret fields, tenant label, `managed-by` label |
| Reconcile | Reads connector Secrets, checks the connection, provisions Airbyte objects and sync jobs. Same Secret contract, but the tenant comes from each Secret (section 5.4). Runs every 15 minutes, and for one instance when the service asks |
| Airbyte | Gets the merged config from reconcile and keeps a copy in its Postgres |

## 4. Catalog

A generator reads every `descriptor.yaml` and its config spec (`connector.yaml` for nocode connectors, `spec.json` for CDK connectors). It writes `connector-catalog.json` into the source tree of the connectors service. The file is committed, and the service embeds it at compile time. The Guards CI job runs the generator with `--check`. The job fails when the committed file differs from a fresh build.

Each connector entry holds:

- `name`, area, title, link to its README, default schedule;
- `fields[]`: `key`, `title`, `description`, `type` (`string`, `integer`, `boolean`, `array`), `items` (`string` or `integer`, for an `array`), `required`, `secret`, `default`, `order`, `format` / `pattern`, `multiline` (only when the spec sets it to `true`), and the limits `minimum`, `maximum`, `min_length`, `max_length`, `min_items`, `max_items` (each one only when the spec sets it);
- `ui_supported`: `false` when the portal cannot draw the form. The generator prints one line with the reason for each such connector. Such a connector is shown, but only an operator can add it.

An entry has no `version`. The release workflow bumps the descriptor version on main and does not regenerate the catalog.

The generator leaves out the fields that reconcile adds by itself: `insight_tenant_id`, `insight_source_id` and the git-proxy fields.

An `array` field is a list of strings or integers, for example the organizations of a GitHub instance. The Secret stores it as a JSON array string (`'["example-org"]'`), as reconcile reads it today. The portal shows it as a list input. The `format` and the `pattern` of an `array` field come from the `items` of the spec, and each item must obey them.

The generator fails when `format` or `pattern` is beside `items`, and when a number, a boolean or a secret has `multiline`. The form cannot hide a secret in a box with many lines.

Two words of the spec change how the portal shows a field:

- `format: regex` marks a regular expression, in a text field or in the `items` of a list. A regular expression can contain a comma, so the portal must not split a list of them at commas.
- `multiline: true` marks a value that can be long. The portal shows a box with many lines. For a list, each line is one item. The word does not change a limit. A list that can hold more than 1000 items also sets `maxItems`.

`ui_supported` is `false` when the spec uses `oneOf`, nested objects or arrays of objects, or when the connector has `settings.fields`. It is also `false` when the spec uses a keyword that the generator does not map, for example `enum` or `if`. A limit that the catalog does not serve also makes it `false`, for example `exclusiveMinimum`, `uniqueItems` or `minLength` under `items`. An item needs no `minLength`, because the API refuses an empty item in every list. Keywords that only document a value, for example `examples` or `description`, do not change it.

A connector that uses the Secret of another connector (`secret.from_connector`) is a **bundled connector**. The other connector is its **main connector**. A bundled connector needs no Secret of its own. It has no form and no catalog entry of its own:

- The entry of the main connector lists its `name` and `title` in `bundled_connectors[]`. For example, the `github` entry lists `github-directory`, and the `zoom` entry lists `zoom-joined`.
- Every required field of a bundled connector must be a field of its main connector. The generator fails when it is not.
- One instance of the main connector gives one instance of each bundled connector, with the same `source_id`, as reconcile does today (`disc_secret_borrowers`). So an admin adds GitHub once, with one form and one token, and also gets the people of its organizations.
- The portal shows a bundled instance as part of its main instance, not as a row of its own. A delete of the main instance removes the bundled instance too, and hides the data of both (section 7.2). But a Secret of the bundled connector with the same `source_id` keeps the bundled instance and its data.

For this rule, the descriptor of `github-directory` sets `secret.from_connector: github`.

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
        name = insight-c-TENANT-SOURCE_ID
        namespace = NAMESPACE-connector-secrets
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
- The name holds the tenant and the `source_id`, not the connector. So Kubernetes refuses a second Secret of one tenant and `source_id` in one atomic create, and the API answers 409. A create never replaces or takes over a Secret that exists.
- The service finds the Secret of an instance by its labels and annotations, not by its name. An operator Secret keeps its name.
- `resourceVersion` of the Secret is the instance revision and the API `ETag`.
- A change replaces the data and the keys that the service writes. It keeps the other labels and annotations, the owner references and the finalizers of the Secret.

### 5.3 Own namespace

Kubernetes RBAC cannot limit Secret access by name prefix or label, and a `patch` returns the whole object. In the app namespace the connectors service could read every Secret: database passwords, the OIDC client secret, the signing key.

So connector Secrets live in their own namespace, `<namespace>-connector-secrets`, where `<namespace>` is the app namespace. The chart creates this namespace and keeps it on `helm uninstall`. The pattern is the same as for the Airbyte auth Secret today: a Role in that namespace and a RoleBinding to a ServiceAccount of the app namespace.

| ServiceAccount | Secrets in `connector-secrets` | Secrets in the app namespace |
|---|---|---|
| connectors service | list, create, update, delete | none (only the Airbyte reader Secret, as today) |
| reconcile | get, list | as today |

The Role of reconcile also lets it read the `connector-secrets` namespace object. A list of the Secrets in a namespace that does not exist answers with no Secret. So before each run lists the Secrets, it reads this namespace. When the namespace does not exist or the read fails, the run logs an ERROR with the namespace and changes nothing.

A full tick can read a listing with no connector Secret while Airbyte holds a source of a connector of this install. Then the tick removes nothing, logs an ERROR with the namespace, and exits with an error. The tick also stops when it cannot read the Airbyte sources for this decision. The run for one instance after a delete is not stopped, so it removes that instance.

### 5.4 Reconcile with many tenants

One namespace holds the connector Secrets of all tenants. Reconcile does not take the tenant from `INSIGHT_TENANT_ID`. In each tick it:

1. Lists all connector Secrets and groups them by the tenant label. It refuses a Secret with no tenant label, or with a label that is not a UUID. It reads a UUID in another spelling, for example uppercase or without hyphens, as its lowercase hyphenated form. The API and reconcile apply one rule to the `source_id`. The API reads only the lowercase hyphenated form of the label (section 6). Exception: until step 4 of the migration (section 9), a legacy Secret in the app namespace takes the tenant from `INSIGHT_TENANT_ID`.
2. Plans each tenant separately: desired instances of the tenant against the Airbyte sources whose `insight_tenant_id` is that tenant.
3. Names the sync CronWorkflow with the rule of section 5.5.
4. Prunes only inside the tenant: it deletes a source, a connection or a CronWorkflow only when its tenant label or `insight_tenant_id` is that tenant. A delete by name checks the tenant label first.

A failure in one tenant does not stop the other tenants. #4385 makes these changes.

### 5.5 Object names

Only the sync CronWorkflow gets a new name. The Airbyte source and connection keep the names of today.

- **Source and connection.** Their names hold the `source_id` and the full tenant (`connector-naming.sh:70`). Two tenants never get one name, so these names do not change. A rename would put the sync state of every install at risk for no gain.
- **CronWorkflow.** Argo refuses a CronWorkflow name of more than 52 characters, and a tenant UUID has 36. So today the name holds only 8 characters of the tenant (`argo.sh:34`). Two tenants can get one name. Also, the prefix rule makes `jira-main` and `main` give one name.

The new CronWorkflow name:

- `key` = the first 20 hex characters of SHA-256 of `<tenant>/<connector>/<source_id>`. A shorter key lets one tenant search for a `source_id` whose name matches an instance of another tenant.
- CronWorkflow: `<connector>-<key>-sync`.
- The full tenant, connector and `source_id` are in the CronWorkflow labels. A label value can have 63 characters, so a tenant UUID fits.
- A reader finds the CronWorkflow of an instance by its labels, not by parsing the name.

A connector name has at most 26 characters (`scripts/ci/connector_wiring.py`), so the name fits the Argo limit. The length of `source_id` does not change the name length. Reconcile still checks that no two instances of a tenant get one name, and refuses the second one.

Kubernetes cannot rename an object. So reconcile adds today's CronWorkflow name shape to `_argo_superseded_names` (`argo.sh:124`). It then deletes the old CronWorkflow when it applies the new one. Without this, each instance has two sync jobs.

Readers that build the CronWorkflow name today, and change to this rule:

| Reader | What it builds |
|---|---|
| `reconcile-connectors/lib/argo.sh:60` | CronWorkflow name |
| connectors `domain/connector_schedules/instance.rs:51` | CronWorkflow name |

The rule has two copies, Bash and Rust. One file of shared test vectors keeps them equal: `src/ingestion/reconcile-connectors/testdata/object-names.json`, with tenant, connector and `source_id` as input and the CronWorkflow name as output. A Bash test and a Rust test read the same file. A change to one copy fails the test of the other copy.

## 6. API

All routes are under `/api/connectors/v1`. Admin only. The tenant always comes from the caller's token, never from the path, the query or the body.

| Method and path | Does |
|---|---|
| `GET /connector-catalog` | The catalog |
| `GET /connectors` | Instances of the caller's tenant, with their status (section 7.4) |
| `GET /connectors/{connector}/{source_id}` | One instance |
| `POST /connectors` | Create: `{connector, display_name, fields}` |
| `PATCH /connectors/{connector}/{source_id}` | Change fields. Needs `If-Match` |
| `DELETE /connectors/{connector}/{source_id}` | Delete. Needs `If-Match` |

Rules:

- A response shows a plain field with its value and a secret field only as `set: true` or `set: false`.
- A secret value never appears in a response or in a log line. Logs carry field keys only.
- `PATCH` is a merge patch. For a secret field: absent means keep, a string means replace, `null` means clear (optional fields only).
- When a `PATCH` changes the value of a `network` field or a `credential_route` field, it must also send each secret field of the connector. Otherwise it answers 400, with one violation for each secret field that it did not send. So an admin cannot send a secret value that another person saved to an address that the admin chooses. A `PATCH` that sends such a field with its stored value needs no secret field.
- `PATCH` starts from all the data of the stored Secret. It keeps each key that the patch does not name, also a key that is not a catalog field, for example a setting that an operator added. It keeps the stored bytes of such a key, also when they are not UTF-8 text. A secret field that the patch does not name counts as present when its stored value is not empty, also when the value is not UTF-8 text. A patch cannot set or clear a key that is not a catalog field.
- The API generates the `source_id` on create: `<connector>-<12 random hex characters>`, for example `github-3f9a1c07be52`. A body with a `source_id` answers 400. The id is a valid label value of at most 39 characters, because a connector name has at most 26 (section 5.5). A bundled instance uses the `source_id` of its main instance (section 4). An operator Secret keeps the `source_id` of its annotation.
- A new instance never gets the `source_id` of another instance, of an operator instance or of a deleted instance. The caller cannot choose the id, and 48 random bits do not repeat in practice. So the API does not compare the new id with the ledger or with the other Secrets. Kubernetes still refuses a second Secret with the same name in one atomic create, and the API then answers 409 (section 5.2).
- Two instances of one connector in one tenant cannot have the same display name. A `POST` or a `PATCH` with a name that another instance uses answers 409 with the code `DISPLAY_NAME_IN_USE`.
  - The API compares the names without the spaces at their ends and without regard to letter case. An instance can change the letter case of its own name.
  - The name of an instance of another connector or of another tenant does not count. The name of an operator instance does not count either. The API shows the display name annotation of its Secret, or its `source_id` when the Secret has no such annotation.
  - So a `POST` that a client sends again after a lost answer makes no second instance while the first one keeps its name. The name is not an idempotency key.
  - The service holds one lock from the read of the names to the write. The chart runs exactly one replica, and stops it before it starts the next one, so two requests at the same moment cannot take one name. One case stays: a write that the caller or the timeout ended can still reach Kubernetes after the service freed the lock.
- A tenant has at most 20 instances in version 1. The limit counts only the connector Secrets of the tenant, not the rows of the ledger. The same limit applies to every tenant. `POST` above the limit answers 409. A configurable limit for each tenant is #4391.
- A field of type `integer` or `boolean` has its JSON type in a request and in a response. A string for it is a violation. The Secret stores the value as text, for example `50` or `true`. Reconcile converts the stored text to the type of the connector spec. An empty stored value is an absent value for every type, in the API and in reconcile.
- An optional field can be absent. In a `PATCH`, `null` removes an optional field and is a violation for a required field.
- A body with a key that the operation does not have answers 400. So a body cannot name a tenant or change the connector or the `source_id`.
- Validation before a write: only fields from the catalog; required fields present; types, `pattern` and `format` correct.
- A list must not have an empty item, or an item with only white space. A problem in a list names the number of the item.
- A `format: regex` value must compile. The connectors run Python expressions, and the API checks them with the Rust crate `fancy-regex`. The API accepts look-around, back references and the other common Python constructs. It refuses some rare forms that Python accepts, for example `(?a)`, `\012` and `(?=a)*`. It also refuses `[` inside a character class, for example `[^[]+`. Write `\[` there: `[^\[]+`. It accepts some forms that Python refuses, for example a look-behind of variable length. The connector reports such an expression when it runs.
- A text has at most 64 KiB. The regular expressions of one field have at most 4 KiB together. A list has at most `maxItems` items, or 1000 when the spec sets no `maxItems`. The values of an instance have at most 1 MiB together, because one Secret holds no more.
- By default, the gateway answers 413 to a request body of more than 1 MiB. The body also holds the keys, the punctuation and the other fields that the request sends. So one request carries less than 1 MiB of values.
- A `pattern` must match the whole value, as in the `pattern` attribute of an HTML input. The API adds the anchors, so the text of the pattern does not need them. The classes `\d`, `\w` and `\s` match the same characters as in the browser. So `\d` matches only the ASCII digits 0 to 9.
- The catalog marks each field that names a network address: `network: url` or `network: host`. The descriptor lists these fields (`egress_fields`). The generator splits a field key into whole words (snake case, kebab case and camel case). It fails when a word is `url`, `uri`, `host`, `hostname`, `server` or `endpoint`, or the field has `format: uri`, and the descriptor does not list the field. A bare subdomain such as `zendesk_subdomain` is not a network field: the vendor domain is fixed. Fields that reconcile injects are not in the catalog.
- The catalog marks with `credential_route: true` each other field that picks the host, the port, the transport security or the one account that a saved credential is used for. A field that selects data in that account, such as a list of organizations, has no mark. The descriptor lists these fields (`credential_route_fields`). Examples are `zendesk_subdomain`, `azure_tenant_id`, `claude_org_id`, `ad_port` and `ad_use_ssl`. With `ad_use_ssl` set to false, the saved bind password travels without TLS. The generator fails when the list names a key that is not a field of the form.
- On write the API checks that a `network` field is well formed, by its text only. A URL must use `https`, have a host, and have no user name, password, space or control character. A host is a host name or an IP address, with no scheme, no port and no path. A host name has labels of ASCII letters, digits, hyphens and underscores between dots. A label is not empty and does not start or end with a hyphen. A host name or an IPv4 address must stay the same, apart from letter case, when a URL parser normalises it. So the API refuses a percent escape, an invisible character, a Unicode host name and an IPv4 address that is not in dotted decimal form. An IPv6 address must give the same address when the parser reads it, in any of its written forms. In a list field, the API checks each item.
- The API accepts a private, loopback, link-local or internal address, and does no DNS lookup. The check does not limit where a connector connects. The egress NetworkPolicy of #4388 is the control. A hosted tenant does not add connectors before #4388 is done.
- An instance of another tenant answers 404, the same as a missing one.
- An instance that an operator manages, or whose connector has `ui_supported: false` or no catalog entry, is read-only. A `PATCH` or `DELETE` of it answers 409, and its row has no revision.
- After a successful `POST`, `PATCH` or `DELETE`, the service starts a reconcile run for the instance (section 7.1). The answer does not wait for the run.
- A `PATCH` that changes no stored value and not the display name writes nothing. It answers 200 with the current revision, starts no run and records no audit event. A stale `If-Match` still answers 412.
- When the write succeeds but the submit of the run fails, the answer is still a success, with the status `checking`. The service logs a warning, and the next scheduled tick provisions the instance. An error answer would make a client send the `POST` again, and that `POST` answers 409, although the instance exists.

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
    A->>P: pick GitHub, fill in the form
    P->>C: POST /connectors
    C->>C: tenant from token, check admin, validate fields and URLs
    C->>K: create Secret (tenant in name and label)
    C->>R: start a reconcile run for this instance
    C-->>P: 201, status checking
    R->>K: read the Secret
    R->>AB: check the connection
    alt check fails
        R->>R: suspend the sync CronWorkflow
        R-->>C: connector.check_failed event, with the reason
        P->>C: GET /connectors
        C-->>P: status failing, with the reason
    else check passes
        R->>AB: create source and connection
        R->>R: create sync CronWorkflow
        R->>AB: start the first sync
        R-->>C: connector.configured event
        P->>C: GET /connectors
        C-->>P: status working
    end
```

What the admin sees:

1. **Pick.** Manage → Connectors → Add connector opens the catalog, grouped by area. A connector with `ui_supported: false` is shown as "Ask your operator".
2. **Fill in.** The form shows the fields of the catalog entry in their `order`. A secret field is a password input. The admin does not see the fields that reconcile adds. For GitHub, the form has the name, the token, the organizations and the start date. A line under the form says that GitHub also brings in the people of these organizations (`github-directory`, a bundled connector, section 4).
3. **Save.** The form closes, and the row of the instance shows "Checking". A notice says: "Saved. Not confirmed yet. The connection check runs now." Save works the same for a new instance and for a change.
4. **Result.** While a row shows "Checking", the list reads the statuses again by itself. The admin can leave the page at any time: the run does not depend on it. After the run, the row shows one of:
   - "Working", when the check passes.
   - "Failing" with the reason, for example that GitHub refused the token. The admin opens Edit, fixes the field and saves again.

The run for one instance:

- **Start.** After a write, the service submits a new reconcile Workflow for the instance. Then it deletes the older reconcile Workflows of the instance. The Workflow:
  - runs the WorkflowTemplate `reconcile-instance`, which runs `main.sh` with `--tenant`, `--connector` and `--source-id`. `main.sh` gets `--tenant`, because two tenants can have the same connector and `source_id`;
  - uses the service account of reconcile. The template and the CronWorkflow of the tick take the pod from one chart helper, so they have the same image, environment and account;
  - has the name `reconcile-<key>-<request id>`, with `key` from section 5.5. Its labels hold the component `connector-reconcile`, the tenant, the connector and the `source_id`;
  - is deleted 1 day after it ends (`ttlStrategy`), as a sync action Workflow is;
  - stops after 10 minutes. The template sets `activeDeadlineSeconds`, not the service.

  Today the admission policy of the connectors service (`_workflow-admission.tpl`) allows only the `ingestion-pipeline` Workflow. It gets a second allowed shape: `workflowTemplateRef` `reconcile-instance` with no service account, because the template supplies the reconcile account, the same `ttlStrategy`, and exactly three parameters: `tenant` (a UUID), `connector` and `source_id` (`^[a-z0-9][a-z0-9-]*$`, so that reconcile never reads a value as an option). The policy refuses every other shape, so the service can use the reconcile account only through this template. The service account also gets the `delete` right on Workflows. The policy allows a delete only of a Workflow that runs `reconcile-instance`, so the service cannot delete a sync Workflow or a tick Workflow.

  The service finds the older runs by these labels and by the name prefix `reconcile-<key>-`. The request id is a UUIDv7, so the name of an older run sorts before the name of the new run. The service deletes only the runs with such a name. So two writes at the same time never delete the newer run. When a Workflow is deleted, Kubernetes also deletes its pod, so a run that checks an earlier revision stops.

  A run that is already gone does not cause a warning. A failed delete, for example a 429 or a timeout, does not stop the write. The service logs a warning. The old run stops at its deadline, and its TTL deletes it. After a write completes, at most one run of the instance stays, except a run whose delete failed.

  The service limits the submits that run at the same time with the semaphore of the sync actions. It waits up to 5 seconds for a free slot, as the schedules do, and keeps the slot until the delete of the older runs ends. The scheduled tick every 15 minutes stays, and it repairs what a failed run left.
- **Lock.** The run and the tick take the instance lock that the schedules and the sync actions use today (`GET_LOCK` on tenant, connector and `source_id`, `schedule_lock.py`). Reconcile waits 60 seconds for it and the service waits 5 seconds, as today. The lock covers only the writes to Airbyte and to the cluster for the instance, which take seconds. The check runs before the lock, because it changes nothing. All tenants share one source definition for each connector and one ClickHouse destination. Before a run creates one of them, it takes the lock of that object (`GET_LOCK` on `#definition/<connector>` or `#destination/<name>`) and looks for the object again. So two runs at once do not both create it. A run takes an object lock under no lock or under the instance lock, and takes no other lock while it holds an object lock.
- **Revision.** Reconcile reads the `resourceVersion` of the Secret before the check. Under the lock, it reads the Secret again. When the `resourceVersion` changed, reconcile stops without a result: the run of the later write, or the next tick, handles the new revision. Before reconcile deletes an object of an instance, it also reads the Secret again under the lock. So a tick that listed the Secrets before the create does not delete the new source.
- **Busy lock.** When reconcile does not get the instance lock or the destination lock in 60 seconds, the run ends without a result. The row stays "Checking", and the next tick handles the instance.
- **Check.** Reconcile asks Airbyte to check the merged config before it creates the connection, and when the config hash changed. Reconcile does the check, not the service, because reconcile merges the fields that it adds, such as the git proxy token. The check call stops after 5 minutes, and then fails with the reason "The connection check did not finish." When Airbyte refuses the check call with a 4xx status, reconcile records a failed check with the reason "The connection check failed." The statuses 401, 403, 408 and 429 are faults of the call, not of the settings, so reconcile does not count them as a refusal. When Airbyte gives no answer, one of these four statuses, or another status than 200, reconcile records no result, and the next tick checks again. A failed check does not change the Airbyte source. An instance syncs only on saved settings that reconcile applied. So reconcile suspends the sync schedule of the instance before it records any failure: a failed check, a failed provisioning, or a save that it cannot use, for example a save without a required field. It suspends each sync CronWorkflow of the instance, also one with an earlier name. When a later check passes, or a later save needs no check, reconcile removes this suspension and provisions the instance. The apply of the sync CronWorkflow then resumes it. A manual pause stays.
- **Bundle.** A main instance and the bundled instances that run on its Secret are the parts of one bundle. The rule is the same for each bundle:
  - The run for a main instance handles the main instance first. Then it handles each other part of the bundle.
  - After the last part, reconcile compares the parts. When a part has unapplied settings, reconcile suspends the sync CronWorkflow of each other part. When no other part has unapplied settings, it removes this suspension. So the parts resume only after every part passes.
  - This suspension has a mark of its own (`bundle_unapplied`). A manual pause, a pause of the operator and a pause of an upgrade stay.
  - Reconcile changes one part at a time, under the instance lock of that part only.
  - A tick compares the parts of each bundle again. So it repairs a run that stopped at its deadline.
  - A bundled instance with a Secret of its own is not a part of the bundle. Its failure does not stop the main instance.
  - Limit: the marks suspend the sync CronWorkflow. They do not stop a one-shot sync. So one part can start one sync while another part has unapplied settings:
    - The main instance fails, and a bundled instance passes on the new settings. Reconcile can then start one sync of the bundled instance. The same is true when the main instance passes and a bundled instance fails after it.
    - Reconcile publishes a connector definition again while a bundled instance still fails. Reconcile can then start one sync of the stopped main instance.
- **Types.** The service saves each value as text. Before reconcile sends the config, it gives each value the type that the connector spec declares for its field: a whole number, a number, or true or false. When a value does not have that form, the instance fails with a reason that names the field, for example "The field page_size needs a whole number." The reason never shows the value.
- **Result.** Each run that gets the lock ends in one result event for the instance, with the `resourceVersion` that it read: `connector.configured`, or `connector.check_failed` when the check or the provisioning failed. A write that changes no config field, for example the display name, gets `connector.configured` without a new check. Reconcile writes the applied `resourceVersion` on the sync CronWorkflow (label `insight.cyberfabric.com/secret-revision`). Each scheduled tick handles every instance that has no sync CronWorkflow, or whose label differs from the `resourceVersion` of its Secret. So a failed check is tried again every 15 minutes, with no action of the admin, and a lost run is repaired.
- **First sync.** Reconcile already starts a one-shot sync when it creates a source (ADR-0008). This does not change.
- **Reason.** The reason is the message of the connector check without a change. When the message holds a piece of a secret value of the merged config, reconcile stores the fixed reason "The connection check failed." A piece is 8 characters in a row of a secret value, or all of a secret value of 4 to 7 characters. Reconcile also looks for a piece in the decoded forms of the message. The service does not scrub the reason. It trims the reason and cuts it to 1000 characters.
- **Reach.** The check opens the same connections as a sync of the instance. The egress NetworkPolicy of #4388 is the control for both. A hosted tenant does not add connectors before #4388 is done (section 6).

### 7.2 Change and delete

- **Change:** the portal shows the plain fields, and dots in the input of each saved secret field. The dots are not a value. The admin edits plain fields, types a new secret to replace the saved one, and can clear an optional secret. The service patches the Secret and starts a run for the instance. The run checks the new config and updates the Airbyte source.
- **Delete:** the portal asks for confirmation: "Its syncs stop, and its data no longer shows in analytics." The service deletes the Secret and starts a run for the instance. The run finds no Secret for the instance. It deletes the source, the connection and the sync CronWorkflow, as reconcile does for a removed instance today. A bundled instance goes with its main instance, unless a Secret of its own with the same `source_id` configures it.
- **Hidden data.** The data of a removed instance does not count in silver and gold. Its rows stay in bronze and staging. The rule covers each instance that reconcile removes, also a bundled instance and an instance of an operator. There is no restore in the product. An operator can restore the data by hand, because the rows stay.
- **No double count.** A connector that an admin adds again gets a new `source_id`. So its data never meets the data of the removed instance.
- **Removal record.** `ingestion_history.connector_removals` holds one row for each (tenant, connector, `source_id`) that reconcile removed. It has no TTL. Reconcile writes the row under the instance lock, before its first delete:
  - A second write for the same instance inserts no row.
  - When the write fails, reconcile deletes nothing and logs an ERROR. The next tick tries again. So a removal never leaves data that still counts without a record.
  - When a run stops after the write, the next tick finds the instance again and completes the removal.
- **Filter.** Every silver model reads its staging models through `union_by_tag` or `without_removed_instances`. These macros leave out the rows of each recorded instance, by tenant, connector and `source_id`. The connector comes from the tag of the staging model. An identity model stores a hash of the `source_id`, so the filter compares that hash too. `github__unowned_commit_emails` gives one `source_id` to an address of several GitHub instances. So this staging model leaves out the removed instances before it selects the `source_id`.
- **Rebuild.** An incremental model keeps the rows that it built before the removal. So reconcile starts one Workflow of the template `connector-removal-rebuild` after the removals of all tenants. The Workflow rebuilds the models downstream of the removed connectors with a dbt `--full-refresh`, under the dbt mutexes of the syncs. It does not run a sync, and it does not rebuild the staging models of the connectors.
  - At most one rebuild runs at a time. It takes every removal that waits. A later removal waits for the next rebuild.
  - The removal row gets `rebuilt_at` when the rebuild succeeds. After a failed rebuild, reconcile logs an ERROR at each tick and starts a new one after 1 hour. Each further failure doubles the wait, up to 24 hours. A removal that no failed rebuild took does not wait. A run for one instance logs a WARN and does not fail.
  - When Insight no longer ships the connector of a removal, no staging model of it selects a rebuild. Reconcile leaves the connector out of the rebuild, sets `rebuilt_at` and logs a WARN. Silver can count its data until another rebuild covers the same models.
  - Until the rebuild ends, analytics still counts the data. The Grafana alert `insight-connector-removal-not-rebuilt` fires when a removal waits for more than 6 hours.
  - A full refresh has no tenant filter, so it rebuilds every tenant, as a major connector bump does.
- **History classes.** `class_git_ci_runs`, `class_git_deployments` and `class_git_deployment_events` have `full_refresh=false`, because they hold history that their source no longer has. So the rebuild leaves the rows of a removed instance in them. Gold reads these classes through `without_removed_data_sources`, which leaves the rows out at each build.
- **The same instance again.** An operator can apply a Secret with the `source_id` of a removed instance. When reconcile configures that instance, it takes the removal record back after the Airbyte source exists and before the first sync. Without this rule, the new data of a running connector stays hidden. When the create of the source fails, the record stays. The next sync brings the old data of the instance back too. SonarQube copies all waiting analyses in one run. Each batch copies the lines of up to 40 analyses before their files.
- **Limits.**
  - A custom metric still counts the rows when it reads a bronze or staging table directly.
  - A v3 custom metric on `class_git_ci_runs`, `class_git_deployments` or `class_git_deployment_events` still counts the rows. The rebuild leaves the rows in these classes, and the metric does not read them through `without_removed_data_sources`.
  - An address in `github__unowned_commit_emails` can have the `source_id` of a removed instance and also be in the commits of another GitHub instance. After the rebuild, such an address is absent from `identity.identity_inputs` until the next sync of a GitHub instance that still runs.
  - SonarQube checks file states again if the Silver line table UUID changes or the row count decreases. It records pending repairs before it saves the new count. An interruption does not remove unfinished repairs from the queue.
  - Each SonarQube Silver model counts failures separately for each analysis. An interrupted group costs no failures. The model retries each incomplete analysis separately. An interrupted solo insert or a completed insert with missing rows costs one failure. Completion clears the count. At three failures the model skips the analysis. The removal rebuild excludes removed instances and keeps their failure counts. If the operator adds the same `source_id` again, `assert_sonarqube_silver_copies` reports any missing copies. Correct the cause and run `dbt run --select tag:sonarqube+ --full-refresh` to clear the failures.
  - `seed_identity_inputs_from_cursor` writes one constant source id for the members of every Cursor instance. So the filter cannot leave out the identity rows of a removed Cursor instance that this seed wrote.
  - When Insight no longer ships a connector, reconcile removes its sources without a record.
- **Stop without delete:** the admin pauses the instance. Pause exists today.

### 7.3 Delete the data of an instance (after version 1)

Version 1 hides the data of a removed instance and keeps it (section 7.2). A later action, "Delete its data", removes it, with a confirmation of its own. Tenant delete (#4390) needs the same purge, so the two come together (#4453). This is the design of the purge:

`source_id` alone does not identify an instance in a tenant. Legacy instances of different connectors share the `source_id` `main` (`extract_secret_loop.py:33`). A bundled instance has the `source_id` of its main instance (section 4). So the purge always filters on the connector too.

- **Scope.** The purge touches only the relations of the connector: its bronze database (`connection.namespace` of the descriptor) and the dbt models in the `dbt_select` of the connector, with their staging models. It never scans the whole catalog.
- **Filter in connector relations.** The bronze database and the staging models of the connector hold only that connector. There the purge deletes the rows with the `insight_tenant_id` and `insight_source_id` of the instance.
- **Filter in shared relations.** A shared silver or gold relation holds rows of several connectors. There the purge deletes by tenant, `insight_source_id` and connector. The relation declares its connector column in `schema.yml` (`meta.connector_column`, for example `data_source`). The purge filters only a relation that declares it.
- **Rebuild.** A relation in scope without `insight_source_id`, or a shared relation without a declared connector column, is not filtered. It aggregates rows of several sources, for example `gold/git_commit_file_line_totals`. After the deletes, the purge rebuilds these relations with a dbt `--full-refresh`. A full refresh has no tenant filter, so it rebuilds every tenant, as a major connector bump does (#4385).
- **Identity.** The purge deletes the identity evidence of the instance, by tenant, connector and `source_id`.
- **Shared source ids.** The API makes `source_id` unique among the instances that admins add. A bundled instance still shares the `source_id` of its main instance. So the connector filter is needed for bundled instances and for legacy instances.
- Silver and gold already leave the rows out, with the limits of section 7.2. The purge keeps the removal record until no row of the instance is left.
- The purge runs after reconcile removes the connection, under the same dbt mutexes as the transforms. It writes a report: each relation, filtered or rebuilt, with the deleted row count.
- The rows of other tenants, other connectors and other instances do not change. A two-tenant test with two connectors that both have `source_id` `main` proves it.
- Tenant delete (#4390) uses the same purge with no `insight_source_id` filter.

### 7.4 Instance status

One function in the service decides the status of an instance. The instance list, the health rows and the schedule answer show this status. No surface computes a status of its own, so two surfaces cannot disagree. The service stores no status. It decides the status from these values:

- the `resourceVersion` of the Secret (the saved revision) and the time of the last save;
- the latest result event for the saved revision, for the main connector and for each bundled connector that runs on its Secret;
- the `secret-revision` label of each sync CronWorkflow;
- the pauses that hold for the instance, and the `bundle_unapplied` mark of section 7.1;
- whether the sync CronWorkflow exists, and whether it is suspended;
- the latest finished sync of the main connector and of each bundled connector;
- the time of the request.

The API sends the status as an object. Its field `state` has one of four values:

| `state` | Other field | When |
|---|---|---|
| `checking` | none | A part has no result for the saved revision, and the last save is less than 1 hour old. Or reconcile did not resume the parts yet, in the same hour. |
| `failing` | `reason` | The check of the main connector did not run in 1 hour, reconcile did not resume the parts in 1 hour, the check of a part failed, or the latest finished sync of a part failed. |
| `paused` | `cause` | The check passed, and a pause holds. |
| `working` | none | The check passed, no pause holds, and no part failed its latest finished sync. |

The instance row and the health row also carry `condition`, the facts behind the status. It has two fields:

| Field | Values |
|---|---|
| `connection` | `{"state": "confirmed"}`, `{"state": "checking"}`, or `{"state": "failed", "reason": <text>, "part": <title or null>}` |
| `pause` | `null`, or the cause: `operator`, `upgrade` or `admin` |

- `connection` follows rules 1 and 2 below. `part` is the catalog title of the bundled connector whose check failed. It is `null` for the main connector and for a check that did not run. `reason` does not repeat the title.
- `pause` follows rule 3 below. A recorded pause also counts while the connection is not `confirmed`. A sync CronWorkflow that is suspended with no recorded pause counts only while the connection is `confirmed`, because reconcile suspends it after a failed check.
- The health row of a bundled connector carries the check of its main instance. Only while reconcile did not resume one of the two (rule 3) can their `connection` differ.
- A failed sync is not part of `condition`.

The service computes `condition` first. The status and the actions come from it.

A health row also names the instance that it shows:

- `title` is the catalog title of the connector. It is the connector key when the catalog does not hold the connector.
- `display_name` and `read_only` are the values of the instance in the instance list. A bundled connector has the values of its main instance.
- `included_with` is the key of the main connector for a bundled connector. The row of the main connector has the same `source_id`. For every other row, `included_with` is `null`.
- `display_name`, `read_only`, `included_with`, `condition`, `status` and `actions` are `null` for a row that the instance list does not hold.

The health answer has one row for each instance in the instance list and for each of its bundled connectors, also before the first sync. `configured` is true for these rows and false for every other row. When the service cannot read the instance list or the sync ledger, the health answer fails as a whole. A row that the instance list holds never has only a part of its values.

A removed connector leaves both answers when reconcile writes its removal record (section 7.2). Until then, the health answer shows it with `configured` false. The record hides only a connector that has no settings: a connector with a Secret that the service can read stays in the answers. A connector without a removal record stays in the health answer until its history expires. The service reads the newest 500 removal records of the tenant. With more records, the health answer shows the connectors of the oldest ones again, with `configured` false.

The service sorts the health rows. A main connector and its bundled connectors with the same `source_id` stay together, the main connector first. The group takes the first of these ranks that one of its rows has:

1. The connection failed.
2. The last sync failed, in the load or in a later step.
3. The connector has another sync, also one that is queued, active or cancelled. The newest activity comes first.
4. The connector is configured and has no sync.
5. The connector is not configured, and no newer or active run shows.

The last sync is the `latest_run` of the row. Without a run, it is `last_sync`. The portal shows the state of the same sync. The file `tests/fixtures/connector-shown-states.json` holds the cases that both must agree on.

The rules, in this order:

1. **No result.** While no result event has the saved revision, the status is `checking`. After 1 hour, the status is `failing` with the reason "The connection check did not run. Insight keeps trying. If this lasts, ask your operator." The `secret-revision` label with the saved revision counts as a passed check. Reconcile writes this label only after a passed check. So the status stays correct after the TTL of the ledger deletes the result event.

   The status also stays `checking` while a bundled connector that runs on the Secret of the main instance has no result for the saved revision. After 1 hour, only the result of the main connector is necessary. A missing result of a bundled connector is not a failure.
2. **Failed check.** When the latest result for the saved revision is `connector.check_failed`, the status is `failing` with the stored reason. The same rule applies to each bundled connector that runs on the Secret of the main instance. The check of the main connector comes first, and the first failure gives the reason. For a bundled connector, the reason starts with its catalog title: "<title>: <reason>". Only a later passed check ends the status. A pause does not show while the check of the saved revision has no passed result. Reconcile suspends the sync CronWorkflow when it records a failure (section 7.1). This suspension is not a pause. It gives no `cause` and no `resume`.

   The service does not count the failure of a bundled connector in these cases:
   - The bundled connector has a stored Secret of its own.
   - Its sync CronWorkflow has a `secret-revision` label. Reconcile removes the label at each failure, so the label shows that a later check passed.

   Limits:
   - The service cannot read a Secret that is outside the connector Secrets namespace. When a bundled connector moves to such a Secret and its check fails there, the older failure stays in the status of the main instance until a check passes.
   - When a bundled connector uses such a Secret, the main instance shows `checking` and refuses sync now for up to 1 hour after each save.
   - An operator instance has no saved revision in the service. When a bundled connector stops such a main instance, the status is `paused` with the cause `operator`.
3. **Pause.** After a passed check, a pause makes the status `paused`. When more than one pause holds, `cause` is the first of this list. The admin cannot lift the first two:
   - `operator`: the operator paused the schedule, or suspended the tenant in the settings of the install. A sync CronWorkflow that is suspended with no recorded pause also gives this cause. The pause stays until the operator lifts it.
   - `upgrade`: an upgrade or a cutover paused the schedule. The pause ends without an action.
   - `admin`: an admin paused the schedule. The admin can resume it.

   When no recorded pause holds and the `bundle_unapplied` mark still stands, the status is `checking` for at most 1 hour after the last save. Reconcile did not resume the schedules yet. After 1 hour, the status is `failing` with the reason of rule 1. This reason can also show for a short time when a part passes a later check and reconcile did not resume the schedules yet.
4. **Syncs.** Otherwise the latest finished sync of each part decides. A part is the main connector or one of its bundled connectors. A running or a cancelled sync is not a finished sync. When the latest finished sync of a part failed, the status is `failing` with the reason "The last sync failed." When it did not finish, the reason is "The last sync did not finish." For a bundled connector, the reason in the row of the main instance names it by its catalog title: "The last sync of <title> failed." Otherwise, and before the first sync, the status is `working`.

An operator instance has no Secret. The same function decides its status, and its check counts as passed.

A bundled connector has a status of its own. Its health row, its schedule answer and its sync now use this status. The same function decides it from these inputs:

- the check of the main instance and of its parts, as in rule 2, also when the bundled connector has a Secret of its own;
- the pauses of the bundled connector;
- the latest finished sync of the bundled connector only.

In the instance list, the row of the main instance uses the checks and the finished syncs of the main connector and of each bundled connector. It reads only the pauses of the main instance.

The status controls sync now. Sync now is accepted only when the status is `working`, or `failing` because of a sync. Otherwise the answer is 409 with `SYNC_UNAVAILABLE`. A suspended sync CronWorkflow also gives this 409, also before the status shows the pause. The service also reads the saved pauses under the instance lock. A saved pause gives this 409, also when the CronWorkflow is not suspended. When the service cannot read the status, sync now answers 503.

A resume of the schedule does not read the status. It lifts the pause that an admin started, also when the status shows another state. When no admin pause holds, the answer is 409 with `EDIT_UNAVAILABLE`.

The instance row, the health row and the schedule answer carry `actions` beside the status. It lists the actions that the service accepts now. It holds `sync_now` when sync now is accepted. It holds `resume` when an admin pause holds, and `pause` when none holds. A connector without a sync CronWorkflow has no schedule actions, so its `actions` is empty. The main connector and each bundled connector have their own sync CronWorkflow. The step that decides the status also decides the actions, and both gates use it. The portal offers only the listed actions. While the operator or an upgrade holds the pause, it offers neither `pause` nor `resume`. The schedule stays open to change, because the service accepts the change. The 409 answers stay for a direct call and for a race.

The portal shows `checking` as "Checking", `working` as "Working", `failing` as "Failing" with the reason, and `paused` as "Paused". It uses these labels everywhere.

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

1. Write a new Secret in `connector-secrets` for each legacy Secret: same connector, `source_id` and data, plus the tenant label in its lowercase hyphenated form.
2. Deploy reconcile that reads both namespaces. When both have a Secret for one (tenant, connector, `source_id`), reconcile uses the new Secret. A legacy Secret has no tenant label, so it takes the tenant from `INSIGHT_TENANT_ID`.
3. Remove the sealed legacy Secrets from gitops. Then delete the SealedSecret objects and the legacy Secrets.
4. Deploy reconcile that reads only `connector-secrets`. From this step every Secret needs a tenant label, and reconcile stops reading `INSIGHT_TENANT_ID`.

Do not delete a legacy Secret or its SealedSecret before step 2. The sealed-secrets controller makes the SealedSecret the owner of its Secret. A delete of the SealedSecret also deletes the Secret, and a reconcile that reads only the app namespace then deletes the source.

The same connector, `source_id` and tenant give the same config hash. The source and the connection keep their names and their sync state. Reconcile replaces the CronWorkflow under its new name (section 5.5). Until step 4 the portal shows a legacy instance as read-only.

The descriptor of `github-directory` sets `secret.from_connector: github` (section 4). A `github-directory` Secret of its own continues to configure its instance until it is deleted. Then the `github` Secret with the same `source_id` configures the instance. A changed `source_id` gives a new Airbyte source and new bronze rows.

## 10. Security

| Threat | Control |
|---|---|
| Tenant A reads or changes tenant B's connectors | Tenant from the token only; tenant in the Secret name and label; 404 for another tenant's instance; two-tenant tests |
| A credential leaks through the API or the logs | Secret fields are write-only; logs carry keys only; a check reason that holds a piece of a secret value is replaced by a fixed reason |
| The connectors service reads platform secrets | Own namespace; no Secret access in the app namespace |
| A tenant points a connector at an internal address (SSRF) | Egress NetworkPolicy for connector pods (#4388) is the control. The API accepts an internal address |
| A non-admin manages connectors | Admin role checked on every route; the portal hides the actions |
| The connectors service deletes a sync Workflow or a tick Workflow | The admission policy allows the service to delete only a Workflow that runs `reconcile-instance` |

Credentials are stored as plain Kubernetes Secrets in etcd and as config in Airbyte's Postgres, the same as today. The operator turns on etcd encryption at rest on a hosted cluster.

## 11. Not in version 1

- A test of the connection before save. Save starts the same check at once, and the row shows its result (section 7.1).
- Delete the data of a removed instance (#4453). It comes with tenant delete (#4390), which uses the same purge (section 7.3).
- Settings fields (HubSpot property selection).
- One connector for GitHub and GitHub directory (#4471). Version 1 keeps two connectors and shows them as one (section 4).
- A credstore or per-tenant encryption keys.
- Durable audit (#4393), a configurable instance limit for each tenant (#4391).

## 12. Work items

| Order | Issue | What |
|---|---|---|
| 1 | #4386, #4438, #4385 | Tenant correctness in the connectors service and reconcile |
| 2 | #4384, #4449 | Tenant list with the first admin; first admin signs in on a clean install |
| 3 | #4447, #4448, #4450 | Catalog with bundled connectors; own namespace; instance API with the reconcile run and the connection check for one instance |
| 4 | #4452 | Portal screens |
| 5 | #4451 | Migration of operator-made Secrets, with `github-directory` as a bundled connector of `github` |
| 6 | #4388 | Egress limits for connector pods |
| After the epic | #4453, #4390, #4471 | Delete the data of a removed instance, with tenant delete; one connector for GitHub and GitHub directory |
