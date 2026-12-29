# DESIGN — Connector Management (`connectors`)


<!-- toc -->

- [1. Architecture Overview](#1-architecture-overview)
  - [1.1 Architectural Vision](#11-architectural-vision)
  - [1.2 Goals, Non-Goals and Anti-Goals](#12-goals-non-goals-and-anti-goals)
  - [1.3 Architecture Layers](#13-architecture-layers)
- [2. Principles & Constraints](#2-principles--constraints)
- [3. Technical Architecture](#3-technical-architecture)
  - [3.1 Domain Model](#31-domain-model)
  - [3.2 Component Model](#32-component-model)
  - [3.3 API Contracts](#33-api-contracts)
  - [3.4 Applying a Schedule](#34-applying-a-schedule)
  - [3.5 The Legacy Reconcile Honours Saved Schedules](#35-the-legacy-reconcile-honours-saved-schedules)
  - [3.6 Database](#36-database)
  - [3.7 Deployment Topology](#37-deployment-topology)
  - [3.8 Interactions & Sequences](#38-interactions--sequences)
  - [3.9 Instance resource settings](#39-instance-resource-settings)
  - [3.10 Starting and cancelling an instance sync](#310-starting-and-cancelling-an-instance-sync)
  - [3.11 Connector instances](#311-connector-instances)
- [4. Compose Stand and CI](#4-compose-stand-and-ci)
- [5. Testing Strategy](#5-testing-strategy)
- [6. Rollout and Rollback](#6-rollout-and-rollback)
- [7. Phase 2: Reconcile in Rust](#7-phase-2-reconcile-in-rust)
- [8. Additional context](#8-additional-context)

<!-- /toc -->

The ingestion team owns the `connectors` backend service.

1. It provides connector health and sync history.
2. It stores the schedule and resource settings of each connector instance.
   The service applies each edit to the instance's CronWorkflow and reads it back.
   Reconcile uses the saved settings each time it renders the CronWorkflow.
3. It starts and cancels individual instance syncs on behalf of tenant admins.

Moving reconcile itself into the service is **Phase 2**, a separate plan made after schedules ship
(Section 7). Version 1 depends on none of it.

The read-side contract of the Connectors page is [connector-health/DESIGN.md](connector-health/DESIGN.md)
and its PRD, which move here from `docs/components/backend/connectors/specs/connector-health/`.

## 1. Architecture Overview

### 1.1 Architectural Vision

Today analytics serves the Connectors page and ingestion intensity from ClickHouse, and the
bash reconcile loop (CronWorkflow `<release>-reconcile-loop`, every 15 minutes) renders one
CronWorkflow per connector instance with the schedule from the Secret annotation
`insight.cyberfabric.com/schedule`, else the descriptor, else `0 0 * * *`. An admin cannot change a
schedule without editing a Secret in GitOps.

The earlier attempt put schedule requests in analytics' MariaDB, had the bash loop read them through
a view, applied them with a one-minute CronWorkflow, and wrote acknowledgements back into analytics'
database. Version 1 keeps the parts of that work that were sound and changes where they live:

- the requests live in the database of a service that ingestion owns;
- that service applies a request to the CronWorkflow in the save request and reads it back, so the
  one-minute loop and the acknowledgement write disappear;
- the bash loop reads the same requests through the same kind of read-only view, now in the
  service's database, so its next render agrees with the save.

| Product decision | Consequence in version 1 |
|---|---|
| D1 a separate service, run entirely by ingestion | `src/backend/services/connectors`, gateway `/api/connectors` |
| D2 analytics keeps the minimum; the UI shows sync status and schedules from the new service | the Connectors page and Ingestion lens call `/api/connectors/v1/...`; analytics loses three routes |

| D4 the minimal service plus changing schedules | exactly that |
| D5–D7 reconcile and history move into the service | re-scoped by the product owner to Phase 2 |
| D8 everything connector-related that exists today moves | the health, syncs and intensity routes move first, unchanged |
| D9 Rust on Gears; D10 the name `connectors` | a Gears host like analytics |
| Save outcome | a save confirms the target, restores after a client refusal or a successfully fenced unchanged job, or keeps an unconfirmed request with an explicit status |

### 1.2 Goals, Non-Goals and Anti-Goals

- [ ] `p1` - **ID**: `cpt-insightspec-connectors-goals`

**Goals.**

1. The three routes move to `connectors` with identical contracts, operation ids and problem
   namespaces. The portal calls them on `/api/connectors/v1`.
2. An admin replaces or clears one connector instance's schedule from the page. The answer says what
   the live CronWorkflow runs and whether that matches the request.
3. A saved schedule survives reconcile passes while its instance is configured. A successful orphan sweep deletes requests for instances no Secret names; an instance returning after cleanup starts with the deployment default and revision zero.

**Non-goals for version 1.** Reconcile in Rust, sync history in MariaDB, Grafana changes,
destructive-operation safety, dbt status, schedule frequency policy. Moving
reconcile into Rust is Phase 2.

**Anti-goals** — version 1 has failed if:

| ID | … |
|---|---|
| A1 | an upgrade fails because the chart expects a Secret or Secret key the install was never asked to create |
| A2 | the schedule API reports `applied` for a schedule the live CronWorkflow does not run |
| A3 | the service and the legacy loop keep overwriting each other's schedule |
| A4 | the service changes any CronWorkflow field other than schedule fields and its rollback-fence annotation, or creates or deletes a CronWorkflow |
| A5 | an outage of the service's database makes the legacy loop fall back to default schedules |
| A6 | a moved route answers differently from analytics today |

### 1.3 Architecture Layers

| Layer | Version 1 adds or changes |
|---|---|
| Portal | the two lenses repointed to `/api/connectors/v1`; the schedule pane |
| Gateway | route `/api/connectors` → `http://<release>-connectors:8088`, always rendered with the service |
| Service | Gears host: REST API with apply on save and reset |
| Service storage | MariaDB database `connectors`: schedule requests and the frozen view the legacy loop reads |
| Warehouse | read-only, unchanged: `ingestion_history.sync_events` |
| Cluster | connector CronWorkflows: read, and patch of the schedule fields only |
| Legacy reconcile | reads saved schedules through the view; renders a `deployment-schedule` annotation |

## 2. Principles & Constraints

- **Apply, then read back.** A schedule is `applied` only when the live CronWorkflow, read in the same
  request, runs it. A write that returned success is not evidence.
- **Own only the schedule.** The service patches `spec.schedules`, `spec.timezone` and the
  `insight.cyberfabric.com/schedule-origin` annotation of a CronWorkflow that already exists, and
  nothing else. Creating, rendering and deleting CronWorkflows stays with the legacy loop.
- **One precedence, evaluated by one party.** Saved > Secret annotation > descriptor > `0 0 * * *`.
  The legacy loop evaluates it when it renders; the service never re-implements the fallback — it
  reads the fallback the loop recorded on the CronWorkflow (Section 3.5).
- **Database passwords from the install.** The service reads its MariaDB and ClickHouse passwords by
  `secretKeyRef` from `mariadb.passwordSecret` and `clickhouse.passwordSecret` (`insight-db-creds` by
  chart convention, required on every install). The scoped account the legacy loop uses is generated
  by a chart hook, which also creates the Secret that holds it; operators provide nothing.
- **Connector credentials in Secrets that the service writes.** A tenant admin adds, changes and
  deletes connector instances through the API (Section 3.11). The service writes each instance as a
  Secret in the namespace `connector_secrets_namespace`, in the contract that reconcile reads. A
  response or a log line never holds a secret value.
- **Fail closed.** The admin gate is identity `GET /v1/me` (admin role id
  `a4d11000-0000-4000-8000-000000000001`); an unconfigured or unreachable identity service is a 500.
  A legacy pass that cannot read the saved schedules leaves every CronWorkflow as it is.
- **Gears and the workspace.** Rust on `cf-gears-toolkit =0.12.0`, `kube 5.0`, `sea-orm 2.0`,
  `clickhouse 0.15`, no new crate: CronWorkflows go through `kube::api::DynamicObject` and
  `Patch::Merge`. Clippy pedantic; no comments outside the repository's tagged forms.
- **Public repository.** Synthetic fixtures only (`example-tracker`); no stand data anywhere.

## 3. Technical Architecture

### 3.1 Domain Model

| Concept | Identity | Notes |
|---|---|---|
| Connector instance | `(connector, source_id)` within one tenant | a schedule needs the newest sealed sweep tick in `ingestion_history.sync_events` to list it; section 7.4 of the [management spec](management/SPEC.md) says when the Connectors page shows it as configured |
| Instance CronWorkflow | `<connector>-<key>-sync` | `key` is the first 20 hex characters of the SHA-256 of `<tenant>/<connector>/<source_id>`; the shared test vectors are in `src/ingestion/reconcile-connectors/testdata/object-names.json`; verified by its labels (`insight.cyberfabric.com/connector`, `insight.cyberfabric.com/tenant`, `app.kubernetes.io/component: connector-sync`) and its `insight_source_id` parameter; the label `insight.cyberfabric.com/source-id` holds the source id |
| Schedule request | `(insight_tenant_id, connector, source_id)`, a revision | 1–10 five-field UTC crons; a cleared request is a tombstone (empty list) that keeps the revision counting |
| Deployment schedule | rendered by the legacy loop | the annotation > descriptor > default fallback, recorded on every CronWorkflow it renders as annotation `insight.cyberfabric.com/deployment-schedule` |

**Schedule status**, computed from the request and the live CronWorkflow:

| Status | When |
|---|---|
| `paused` (Paused) | the live CronWorkflow has `spec.suspend: true`, regardless of the saved request; no next runs are shown |
| `applied` | a request with crons, and the live CronWorkflow runs exactly those crons, `timezone: UTC`, origin `api` |
| `inherited` (Default) | no saved crons, and the live CronWorkflow matches the deployment annotation's crons and origin in UTC |
| `pending` (Waiting for reconcile) | a CronWorkflow exists but differs: `awaiting_reconcile` when no crons are saved and its deployment annotation is missing or invalid, otherwise `different_schedule` |
| `pending` (Not scheduled yet) | no CronWorkflow exists; `pending_reason: no_cronworkflow` |

Status is computed for each read. A cluster read failure returns `status: null` and `read_error`,
so unavailable state is explicit. Reads take no instance lock or save slot and compute status from their own live observation.

### 3.2 Component Model

```mermaid
flowchart LR
    portal[Portal] -->|/api/connectors/v1| gw[Gateway] --> api
    subgraph svc[connectors, one replica]
      api[HTTP API] --> health[Health and syncs read]
      api --> sched[Schedule store and applier]
    end
    api --> idn[Identity /v1/me]
    health --> ch[(ClickHouse)]
    health --> db
    health --> k8s
    sched --> ch
    sched --> db[(MariaDB connectors)]
    sched --> k8s[CronWorkflows]
    hook[Account hook] --> db
    loop[Legacy reconcile loop] -->|read requests; delete removed requests| db
    loop --> k8s
```

| Component | Responsibility |
|---|---|
| Health and syncs read | `domain/connector_health/` moved from analytics: ClickHouse ledger, order of the rows, caps |
| Schedule store and applier | validation, revisions and DTOs from the store branch; the save sequence of Section 3.4 |
| Account hook | a chart hook that creates the scoped schedule account for the legacy loop and its Secret (Section 3.5) |

### 3.3 API Contracts

The service serves `/v1/*`; the gateway strips `/api/connectors`. Every route requires a gateway JWT
(401 from the host) and the admin role (403), and answers errors as `application/problem+json`.

| Method | Path | Operation id |
|---|---|---|
| GET | `/v1/connector-health` | `analytics_api.connector_health.summary` |
| GET | `/v1/connector-health/{connector}/syncs` | `analytics_api.connector_health.syncs` |
| GET, PUT, DELETE | `/v1/connectors/{connector}/{source_id}/schedule` | `connectors_api.schedules.get` / `.put` / `.delete` |
| GET, POST | `/v1/connectors` | `connectors_api.instances.list` / `.create` |
| GET, PATCH, DELETE | `/v1/connectors/{connector}/{source_id}` | `connectors_api.instances.get` / `.update` / `.delete` |

**Moved routes.** Paths, parameters, bodies, status codes, caps, operation ids and problem
namespace (`gts.cf.insight.analytics_api.connector_health.v1~`) are exactly analytics' today. Two additions arrive with
schedules: `schedule.origin` accepts `api`, and each `ConnectorHealth` row gains a nullable
`schedule_request {revision, crons, last_observation: {status, observed_at}, read_error}` read from the service's
own database. Each summary request lists the live CronWorkflows once, joins by verified instance
identity, and computes each status against the saved request. It replaces the row's schedule with
the live schedule so Next sync follows it immediately. When only the read of the CronWorkflows fails, the summary keeps the sync history, sets `schedule_read_error`, and
clears schedule fields instead of guessing a status. An invalid source id, excessive job-name length, identity mismatch or invalid schedule affects only its own row: that row has no schedule or observation and carries `schedule_request.read_error`, shown as Unavailable. Other rows keep their statuses. `last_observation` dates this request's read;
it is a response field, with no observation cache in MariaDB.

**Schedule routes.** The path keeps the store branch's `/v1/connectors/{connector}/{source_id}/schedule`
so the editor's client and mocks change only their base URL.

- `GET` → 200 `ScheduleResponse`, `ETag: "<revision>"`.
- `PUT` — `If-Match: "<revision>"` (one quoted decimal; `"0"` before the first save),
  `Content-Type: application/json`, body `{"crons": [...]}` (`deny_unknown_fields`, 1–10 items) →
  200 with the new `ETag`.
- `DELETE` — `If-Match` — writes a tombstone → 200.

```json
{
  "connector": "example-tracker",
  "source_id": "main",
  "revision": 3,
  "requested": {"crons": ["0 6 * * 1-5"], "updated_by": "00000000-0000-4000-8000-000000000001", "updated_at": "2026-01-15T09:12:00.000Z"},
  "live": {"crons": ["0 6 * * 1-5"], "timezone": "UTC", "origin": "api", "suspended": false, "observed_at": "2026-01-15T09:12:01.204Z"},
  "inherited": {"crons": ["0 4 * * *"], "origin": "descriptor"},
  "status": "applied",
  "pending_reason": null,
  "next_reconcile_at": null,
  "reconcile_interval_secs": null,
  "read_error": null
}
```

`live` is the CronWorkflow read in this request (null when none exists); `inherited` is its
`deployment-schedule` annotation (null when absent).

`next_reconcile_at` and `reconcile_interval_secs` estimate the next reconcile pass and the interval
between its next two fires for every pending reason. The service reads the CronWorkflow named by
`reconcile_workflow_name` (the chart supplies `<release>-reconcile-loop`), uses its schedules and
timezone, and returns null for a missing, suspended, unreadable or invalid reconcile CronWorkflow.
These estimates never cause a schedule request to fail.

**Order of checks** on `PUT` and `DELETE`: admin (403) → body and cron validation (400, with
`crons[i]` field names; robfig-compatible five-field subset from the store branch's
`validation.rs`; no `@` descriptors, `TZ=`, L/W/#, seconds or never-firing calendars; a `timezone`
field refused) → `Content-Type` (415) → `If-Match` present (428) → the instance is configured, or for
`DELETE` has a stored request (404) → slot wait (503 after five seconds) → instance lock (503 after five seconds) → revision (412
with the current `ETag`; 409 when the counter is exhausted) → write → apply (Section 3.4) → answer.

| Status | When |
|---|---|
| 400 / 415 / 428 | as above |
| 403 | not an admin |
| 404 | unconfigured instance; for `GET`/`DELETE`, neither configured nor stored |
| 409 | revision counter exhausted, or Reset has no recorded deployment schedule |
| 412 | stale `If-Match`; carries the current `ETag` and `context.revision` |
| 500 | identity unconfigured or unreachable |
| 503 | the database is unavailable, a pool connection, slot or instance lock is busy, or a client-refused or successfully fenced unchanged patch restores the previous row |

A client-refused save or an unknown patch fenced at the confirmed previous schedule restores the
previous row and returns 503. The detail says that the schedule did not change, and the service
logs the reason. When Kubernetes refuses the patch of a schedule save, `context.reason` is
`CLUSTER_REFUSED`. A conflict with another writer (409) and a rate
limit (429) do not have this code, because a retry can pass. Pool exhaustion before any
write, a busy instance or exhausted save slots return a response that says to try again. Reset without
its deployment annotation returns 409. If restoration fails, the 503 detail says that the schedule is
saved but not in use yet, and the service logs the failure. The detail names no cluster error.
An accepted or unknown patch whose verification cannot be read keeps the saved request and returns
200 with `status: null` and `read_error` (Unavailable). A readable job running a different schedule
keeps the request as Waiting for reconcile unless a successful fence establishes that the previous schedule remains in effect. The editor
reloads after a failed save and shows one sentence. The sentence says that the schedule did not change,
or that the schedule is saved but not in use yet. If the default schedule is not known, the sentence says when
to try a Reset again. When `context.reason` is `CLUSTER_REFUSED`, the
sentence says to ask the operator. The editor shows any other service sentence as it is. Initial loading uses a neutral label; Unavailable requires a completed failed read.

**Audit events.** Each successful admin write emits one event to the `insight.audit.events` topic.
These are the writes:

- `POST` on the instances, and `PATCH` and `DELETE` on an instance.
- `PUT`, `PATCH` and `DELETE` on the schedule, and `PUT` on the suspension.
- The start and the cancel of a sync.

The event names the tenant of the caller, the caller and, for a view-as request, the real admin. Its
target is the `connector_instance` `{connector}/{source_id}`. Its details hold the new revision and
the changed fields, or the `sync_id` of the run. An instance event holds the keys of the fields,
never their values. A refused or failed request emits no event.
[Audit events](../../audit/AUDIT-EVENTS.md) gives the envelope and the actions.

### 3.4 Applying a Schedule

- [ ] `p1` - **ID**: `cpt-insightspec-connectors-seq-apply`

After the membership check, an owned Tokio task runs the slot wait and the complete locked save.
The handler awaits that task; a client disconnect or the in-process API gateway's 60-second request
timeout leaves it running through confirmation, restoration and release. This protects request
cancellation; process termination still needs reconcile. The task retains the request's tracing span.
Each cluster call in a save has a three-second timeout. At most ten sequential calls, including Reset
validation, conflict retry, confirmation, fencing, conflict readback and reconcile timing, bound cluster
I/O to 30 seconds. The slot wait is five seconds. Lock acquisition allows one second for a pool
connection, one second for its key query, and six seconds for `GET_LOCK` (whose named-lock wait is
five seconds); release allows one second. Every repository read, write and restore has a two-second
client deadline covering acquisition and execution. The shared pool allows one second for acquisition
and initializes each connection with a one-second MariaDB statement limit; only `GET_LOCK` overrides
that statement limit to six seconds. Four repository operations add at most eight seconds, giving a
52-second upper bound on post-membership save I/O, including rollback and release. Authentication and
membership checks run before this sequence and before any write. The chart and local gateway set
`defaults.request_timeout: 60s`; disconnecting at that boundary leaves the owned save task running.
Schedule reads use neither save gate.

The locked sequence uses MariaDB `GET_LOCK`, scoped to the database and held on one pinned connection:

1. Compare `If-Match` with the stored revision and retain the complete previous row. For Reset,
   read the CronWorkflow and require a valid deployment annotation if the object exists; a refusal
   leaves the row untouched. Write the request or tombstone. An identical normalised list keeps
   the row, revision, caller and timestamp unchanged.
2. Re-read the stored request and the CronWorkflow, verifying its name, labels and source parameter.
   A nonempty request targets its crons, UTC and origin `api`, including objects without a deployment
   annotation. Reset targets the annotation's crons and origin.
3. If no CronWorkflow exists, keep the request and answer Not scheduled yet. Otherwise patch the
   schedule fields with `metadata.uid`, `metadata.resourceVersion` and field manager
   `insight-connectors`. Re-read and retry a 409 once. An already matching live schedule needs no patch.
4. Read back before reporting Applied or Default; a suspended job reports Paused. After a refusal,
   second conflict, timeout, unreadable response or mismatch, read once more. A job running the
   target confirms success, including a patch whose response was lost.
5. Restore the exact previous row, or delete a newly inserted row, only when no patch was sent,
   the cluster refused it with a client error, or an unknown patch is fenced at the confirmed previous
   job schedule. A timeout or server error may leave a patch in flight: send a metadata-only merge
   patch with the confirm read's UID and resourceVersion and a fresh service-owned
   `insight.cyberfabric.com/schedule-fence` annotation. Success advances the version and prevents the
   late patch from landing, so restoration is safe. A conflict or failed fence keeps the request and
   reads again: report Applied when the target runs, Waiting when it differs, or Unavailable when
   unreadable. An accepted or unknown patch with unreadable confirmation keeps the request and
   reports Unavailable with the read reason. A different readable schedule keeps the request as Waiting for reconcile. Restoration
   failures report saved-but-not-applied and are logged.
6. Release the lock after applying or restoring. Release failure is logged and the connection is
   closed; it does not replace the completed save result.

**Deployment schedule.** The legacy loop records its annotation > descriptor > default evaluation
on each CronWorkflow. Reset uses that value immediately; the next pass refreshes it if deployment
inputs changed. The annotation is required only for Reset.

**Shared lock.** Saves, reconcile applies and orphan-row deletion use `GET_LOCK(SHA2(CONCAT(DATABASE(), '/', '<tenant>/<connector>/<source_id>'),
256), <wait_seconds>)` on the connectors database, with a five-second wait for saves and sixty seconds for reconcile. Reconcile reads the row freshly and holds that same
connection through applying the instance's CronWorkflow. A save, an apply and deletion of a removed request serialize at this
boundary. Manual edits or a service interruption between write and patch can leave a saved request
pending until reconcile. Schedule and summary reads observe live state without taking this lock or a save slot.

### 3.5 The Legacy Reconcile Honours Saved Schedules

- [ ] `p1` - **ID**: `cpt-insightspec-connectors-legacy-reader`

The reconcile branch's work, retargeted from analytics' database to `connectors` and without the
acknowledgement write:

- **Reader.** `python/read_connector_schedules.py` (PyMySQL, pinned in
  `src/ingestion/scripts/bootstrap-db/pins.env` and installed by hash in the toolbox) reads
  `connector_schedule_requests_v3` once per pass, only the rows of `INSIGHT_TENANT_ID`, bounded
  (10,000 rows, 4 MiB, 10-second statement time). `lib/connector-schedules.sh` exposes the
  lookup; an empty list is a tombstone and falls through to the deployment schedule. Live applies use `python/apply_connector_schedule.py`:
  take the instance lock, read only that instance's row, render the final schedule fields and run
  `kubectl apply` before releasing the lock on the same connection. The pass-start snapshot serves
  dry-run reporting; a CronWorkflow's applied schedule comes from the locked read. Narrow runs and
  adopt use the same apply path. Lock timeout leaves that instance unchanged and counts it failed.
- **Precedence.** `reconcile_resolve_schedule` returns saved (`api`) > annotation > descriptor >
  default, and `reconcile_resolve_deployment_schedule` the last three. A failed read of the Secret or
  descriptor never falls through to a default.
- **Fail closed (A5).** When the view cannot be read, the pass leaves every CronWorkflow's apply out
  and counts one failure; running CronWorkflows keep their schedules. New instances get their
  CronWorkflow on the next pass that reads the view.
- **Deployment schedule annotation.** `render_cronworkflow.py` and `cron-workflow.yaml.tpl` gain
  `insight.cyberfabric.com/deployment-schedule`, a JSON string `{"origin": …, "crons": […]}` rendered
  as a quoted YAML scalar, on every CronWorkflow. It supplies the Reset target (Section 3.4).
- **Removed instances.** Resource pruning and whole-connector cascade removal proceed independently
  of the schedule database. Each eligible live pass reads the Secret annotations afresh, independently
  of descriptors, then runs `python/sweep_connector_schedules.py`: list schedule row identities and
  delete every pair no Secret names, including whole removed connectors and rows a save recreated
  after removal. A Secret keeps its row even when this build does not ship its connector or cannot
  parse its descriptor.
  Each delete uses `delete_connector_schedule.py` under the shared instance lock on one connection.
  A missing row succeeds. A failed orphan delete logs its connector and source id in the structured log.
  A sixty-second lock timeout or database failure counts a failure; the next pass retries from the rows
  themselves. `--connector` scopes the sweep; `--source-id`, `--no-gc` and dry runs skip it. A failed
  initial Secret-plan read stops the pass; a failed sweep-time Secret read skips deletion and counts
  a failure. Once cleanup succeeds, a returning instance inherits its deployment schedule at revision
  zero. Lock release failures after successful applies or deletes are logged; connection closure
  releases the lock and preserves the completed operation's result.
- **Schedule account.** `charts/insight/templates/connector-schedules-account-job.yaml`
  (pre-install/pre-upgrade hook Job at weight 15, after the service's migrate hook at 10, with its own
  ServiceAccount and Role) runs `provision_schedule_secret.py` from the toolbox image as MariaDB root
  (`insight-db-creds` key `mariadb-root-password`, which the svcdbs hook already uses). It reads the
  Secret `insight-schedule-db` or, when absent, generates a password and creates it. The default user
  is `insight_schedule_<connectors.databaseName>`; derived user and role names longer than 80 characters
  retain a readable prefix and a stable hash suffix. `global.connectorSchedules.database.username`
  overrides the default. Each installation sharing a MariaDB server uses a distinct connectors
  database. The role holds `SELECT` on the view `connector_schedule_requests_v3`.
  It holds `DELETE ON <connectors.databaseName>.connector_schedules` and column-level `SELECT (insight_tenant_id, connector, source_id)`
  on that table for the delete predicate. No other grants are accepted. The deploy hook adds missing
  grants to an existing compatible role.
  The hook refuses incompatible existing grants or credentials without changing them; it never
  resets an existing account's password. It revokes only `SELECT` on the views
  `connector_schedule_requests_v1` and `connector_schedule_requests_v2`, because they show the
  rows of every tenant. On upgrade, a hook-managed Secret
  with an older username is updated with the derived username and a fresh password before account
  provisioning, so retries reuse the saved credentials. The old account remains untouched.
  The reconcile CronWorkflow gets `CONNECTOR_SCHEDULES_DB_*` from that Secret and the chart.
- **Only with the ingestion templates.** The hook and the env are rendered only with
  `ingestion.templates.enabled`; without the env the loop reads no schedules and behaves as today.
- **Dropped from the branch.** `acknowledge_connector_schedule.py`, `read_schedule_cronworkflow.py`,
  the acknowledgement grant, `test_schedule_acknowledgements.py`, the `schedule-db-password` key in
  `insight-db-creds` and the `compose-app-secrets.sh` / `insight-init.sh` changes (the hook generates
  the credential), the unrelated `service_token.rs` change, everything in analytics.

### 3.6 Database

Database `connectors` on the install's MariaDB, always created by `mariadb-init-svcdbs-job.yaml`.
The schedule and resource settings use these objects.

| Object | Columns | Writer |
|---|---|---|
| table `connector_schedules` | `insight_tenant_id BINARY(16)`, `connector`, `source_id` (PK, ascii), `crons JSON` (CHECK array; empty = tombstone), `resources JSON` (nullable), `has_schedule_revision BOOLEAN`, `revision BIGINT UNSIGNED` (CHECK ≥ 1), `updated_by BINARY(16)`, `updated_at DATETIME(3)` | the API; legacy orphan sweep deletes removed instances |
| view `connector_schedule_requests_v1` | `connector`, `source_id`, `revision`, `crons`; `SQL SECURITY DEFINER` | — (no reader; it shows the rows of every tenant) |
| view `connector_schedule_requests_v2` | Same columns and `resources`; `SQL SECURITY DEFINER` | — (no reader; it shows the rows of every tenant) |
| view `connector_schedule_requests_v3` | `insight_tenant_id` and the columns of v2; `SQL SECURITY DEFINER` | — (reconcile reads the rows of its tenant for the pass snapshot and under the instance lock) |

Each view has a frozen contract. The migration creates each new version beside its predecessor.
Requests and tombstones retain their revisions until an eligible live reconcile pass sweeps the removed
instance's orphan row; a returning instance begins at revision zero. No background
retention task runs.

### 3.7 Deployment Topology

| Aspect | Value |
|---|---|
| Image | `src/backend/Dockerfile` targets `build-connectors` / `connectors`; binary `/app/connectors`; port 8088 |
| Chart | subchart `src/backend/services/connectors/helm` (`insight-connectors`); umbrella dependency alias `connectors`, always deployed |
| Gateway | route `/api/connectors` with `stripPrefix: true`, `timeoutMs: 135000` (as `/api/analytics`, for intensity), always rendered with the service; the compose table has the same route |
| Replicas | exactly 1 (the render fails otherwise), `strategy: Recreate`; capabilities `[rest]` |
| Database and passwords | host, port, user and names from `mariadb.*`, `clickhouse.*`, `connectors.databaseName` as Deployment env; passwords by `secretKeyRef` from `mariadb.passwordSecret` and `clickhouse.passwordSecret`; the migrate hook (weight 10) uses the same env; nothing added to `templates/secrets.yaml` or `compose-app-secrets.sh` |
| RBAC | With cluster integration enabled, Role `<release>-connectors` grants `get`, `list`, `watch`, and `patch` on CronWorkflows, plus `create` on Workflows alongside the same four verbs. The observer lists pods and can get only the configured Airbyte credential Secret. Platform bindings cover the pod and Secret access if Airbyte runs in another namespace. Admission limits Workflow creates and updates by the connectors service account. Role `<release>-connectors-connector-secrets` grants `list`, `create`, `update` and `delete` on Secrets in `<namespace>-connector-secrets`. These resources are absent when cluster integration is disabled |
| Probes | `/health`; the host reports REST readiness |

Configuration keys (`APP__gears__connectors__config__…`): `database_host`, `database_port`,
`database_user`, `database_name`, `database_password` (or `database_url` in compose);
`clickhouse_url`, `clickhouse_database`, `clickhouse_user`, `clickhouse_password`; `identity_url`;
`tenant_id` (`authenticator.oidc.defaultTenantId`); `namespace`; `cluster__enabled` (subchart `cluster.enabled`, default true; false in compose);
`reconcile_workflow_name` (`<release>-reconcile-loop` in the chart).

The umbrella sets `cluster.enabled` from `ingestion.templates.enabled`. Only cluster integration
requires `tenant_id` and `namespace`; with it disabled, the chart omits the tenant configuration
and environment variable, and the service starts without a Kubernetes client. The migrate step
writes `tenant_id` into the schedule and suspension rows that have no tenant.

### 3.8 Interactions & Sequences

```mermaid
sequenceDiagram
    participant P as Portal
    participant S as connectors
    participant D as MariaDB
    participant K as Kubernetes
    participant L as Legacy loop

    P->>S: PUT schedule (If-Match "2")
    S->>D: lock; revision 2 → 3; re-read
    S->>K: get CronWorkflow; merge patch (uid, resourceVersion); read back
    S->>D: unlock
    S-->>P: 200 applied
    L->>D: lock; read instance view (revision 3)
    L->>K: kubectl apply, origin api, same crons — no change
    L->>D: unlock
    Note over S,L: shared instance lock serializes save and reconcile apply
```

### 3.9 Instance resource settings

Use the admin schedule endpoint at `/v1/connectors/{connector}/{source_id}/schedule`.
`PATCH` with `If-Match` merges resource overrides and returns the revision in `ETag`.
Omit a field to retain its override. Send `null` for a field to inherit its chart default.
The schedule `PUT` and `DELETE` act on the schedule.

The `resources` response object has `requested`, `live`, `inherited`, `status`, and `read_error`.
The service compares the effective settings and both pod patches with the CronWorkflow's parameters.
It reads the chart defaults from the CronWorkflow's `insight.cyberfabric.com/deployment-resources` annotation.
Before writing overrides, the service checks CPU and memory together against each matching node's allocatable resources.
It includes the configured Airbyte replication containers and init request when calculating that pod's size.
The size check includes cordoned and unready nodes. The service returns HTTP 422 if the request cannot fit.
The reason code is `UNSCHEDULABLE` when smaller values can fit, and the message asks for smaller values.
The reason code is `NO_MACHINE` when no value can fit, and the message sends the admin to the operator.
That occurs when no node matches the Airbyte node selector, or when the cluster lists no node.
It also occurs when the fixed requests of the pod exceed each matching node.
A node list error leaves the standard field validation in effect.
A refused patch restores the previous database row. Uncertain writes use the schedule's readback and fence rules.

HTTP 200 confirms the save only. At load time, the trigger or poll step checks whether the Airbyte pod fits the live cluster.
If the pod is too large, the step fails the load immediately and records `airbyte_pod_too_large`.

Reconcile reads the latest overrides under the instance lock and applies them to the CronWorkflow or one-shot Workflow.
The connectors service and reconcile build `dbt_pod_patch` and `identity_pod_patch` from the effective settings.
The pipeline passes each JSON patch to its WorkflowTemplate, which substitutes it as the `podSpecPatch`.
Both parameters default to `{}` when the workflow omits them.
Argo passes `sync_resources` to Bronze for Airbyte sizing.
The trigger or poll step updates the dedicated source allocation before launch when a saved size differs.
Reconcile removes the managed sync allocation on the next pass after both effective sizes are cleared.
The [chart README](../../../../../charts/insight/README.md#configure-connector-instance-resources) lists the fields and their units.

By default, the ClickHouse provisioning job sets the sync user's total memory budget to 60% of the lowest server limit among answering replicas.
Provisioning stops if an answering server uses the host memory to set its limit.
Set `clickhouse.syncUser.totalMemoryBytes` to supply the total directly.

The history observer reads Airbyte settings from `sync_resources` on the submitted Workflow.
For dbt and identity seed attempts, it records the CPU and memory requests from the corresponding pod patch.
It reads the dbt query memory limit from `dbt_pod_patch`.
Under the Lease, the trigger and poll steps list nodes and read pods from the configured namespaces.
The steps use the trigger account for Kubernetes capacity reads and Workflow updates.
The admission policy limits the trigger account to launch annotations on its own Workflow and to the creation of the capacity Lease.
The chart creates the policy and its `Deny` binding when it renders the ingestion templates and `clusterResources.create` is `true`.
The cluster must serve `ValidatingAdmissionPolicy` and `ValidatingAdmissionPolicyBinding` in `admissionregistration.k8s.io/v1`.
The trigger or poll step records a capacity wait when no schedulable node can fit the estimated pod now.
A young Pending Airbyte job can also hold the queue. The age limit defaults to 30 minutes.
The size check includes matching cordoned and unready nodes and ignores `node.kubernetes.io/*` taints.
The size check excludes nodes with other blocking taints unless the configured tolerations match those taints.
The check subtracts requests from visible, scheduled DaemonSet and mirror pods that are active and have no deletion timestamp.
If matching nodes exist and none can hold the estimate, the step records `airbyte_pod_too_large` and fails before submission.
If no node matches the selector, the step waits for capacity.
If the scheduler cannot place the first replication attempt for the configured interval, the poll step cancels the Airbyte job.
The poll step uses its configured outage limit to wait for cancellation confirmation.
After confirmation, the poll step waits for capacity and uses the existing admission check to send a new job.
The Workflow annotation records the withdrawn job and the start of the capacity episode.
It records the scheduler reason when available and a flag when another sync is active.
The default wait limit is six hours from the start of the episode.
At the limit, the step closes the wait and records `airbyte_capacity_wait_exceeded`.
The step can stop the load when the observer is down.
The launch claim closes the wait before job submission.
The observer stores each observed withdrawal in the waits of the Bronze attempt for that Workflow execution.
When the observer sees a withdrawal for the recorded job, it clears the job, start time, record count, and job reason from the attempt.
The withdrawal record can precede cancel confirmation. If the poll step abandons the withdrawal, the observer removes the job ID from the wait.
The service warns when an open wait belongs to a capacity episode that exceeds three hours.
The episode includes later waits for the same execution, including a wait for placement of a new job.
The observer closes an open wait when the Workflow ends and keeps the stage outcome.
The observer keeps each connector instance's latest successful run when it prunes older runs.
The observer uses the Workflow start time to distinguish Bronze attempts across Argo retries.
A retry adds a Bronze attempt only if it runs the trigger or poll step, or records a capacity wait.
When the Workflow has a launch mark, a Bronze attempt takes its Airbyte job only from the launch mark of its own execution.
When an attempt gets a job it did not have, the attempt takes the start time, records and reason of that job.
A poll step that fails before it has a job fails with `stage_failed`.
The observer uses the actual replication pod request from the launch receipt when available.
The observer waits ten minutes after a dbt or identity seed attempt ends before it records peak query memory.
It reads the query log by the stage's `log_comment`.
The observer records the largest query memory and preserves the pod memory failure reason.
The observer deletes old completed runs in batches. The foreign key removes their attempts and waits.
History reads use the instance index to select the latest run and the latest successful run.

The observer records a pending connection mutex on the `pipeline` DAG as a `connection` wait on Bronze.
It reads the mutex key from `synchronizationStatus.waiting` and the holder from the matching entry in `status.synchronization.mutex.waiting`.
The wait starts at the DAG start time or, if absent, the queue time.
If the admission step coalesces the run, the observer closes open Bronze attempts and their waits at the workflow end time.
The observer stores the holder's workflow name. The history API matches that name to a run of the same connector instance.
For a `connection` wait, the API returns the UTC start time in `holder_started_at` in RFC 3339 format.
A `connection` wait has no warning or timeout.
If the result contains no matching run, `holder_started_at` is null and the page shows a generic lock message.

The history API returns the flag for a capacity wait and the workflow name in `holder` for a writer lock (`lock`).
The Connectors page shows the scheduler reason and renders a generic label from the flag.
The Bronze step shows one summary for all withdrawn jobs, with their count. The last withdrawal decides whether it shows a wait to send again or a new job.
The summary opens to list each distinct scheduler reason once.
If the last wait closes without a new job, the summary shows only the cancellation for lack of capacity.
The history strip, table, and count include each withdrawn job as part of its run. A withdrawal does not mark its run as failed.
If the page has no readable run history, it uses the job history. That view counts cancelled jobs as failed, including withdrawn jobs.

The page sorts the combined history before it applies the limit.
The table uses this order from top to bottom. The strip uses it from right to left.

1. Active syncs with status `running`, `loading` or `transforming` and no open `connection` wait.
2. All other active syncs without that wait, including syncs that start, wait for a writer or capacity, or cancel.
3. Active syncs with an open `connection` wait.
4. Finished syncs, newest first.

Each active group shows the oldest sync first.
The first entry supplies the default selection. An explicit selection follows the run or job ID across refreshes.
The timeline starts at the workflow start time and includes the initial wait.
The run duration starts at the earliest stage start time and excludes post-sync checks.
If no stage starts before the run ends in the initial queue, the run duration is null.
If the observer misses the start of the latest Bronze attempt or all stage starts, the service uses elapsed workflow time.
It subtracts recorded waits on the first attempt.
A later transformation start cannot replace a missing Bronze start.
Before the first stage starts, the table shows **Queued** with the elapsed wait time.
The selected run shows this time once in **Run steps**.
For a connection wait, the page shows `after HH:mm:ss` when the holder's start time is available.
If the holder started on an earlier UTC day, the hint includes the day and month.
The tooltip shows the full date and time in UTC.
Select the hint in the table to open the queued run.

### 3.10 Starting and cancelling an instance sync

The portal asks for confirmation before either action. Both operations require an admin. The
service finds the CronWorkflow and the run in the tenant of the caller's session. Each operation
addresses one connector and source.

`POST /v1/connectors/{connector}/{source_id}/syncs` takes a UUID in `Idempotency-Key`. A retry
returns the same Workflow's sync ID while the Workflow exists. The service first verifies that the
caller's tenant has the configured instance. Then it takes a sync slot and the instance lock used
by schedule edits and reconcile, verifies the CronWorkflow, and rejects a paused schedule or an
active run. It submits a namespaced `ingestion-pipeline` Workflow
with the instance parameters and the same connection mutex as a scheduled run. The pipeline can
coalesce a scheduled run after a qualifying manual run succeeds.

The `<release>-connectors` service account may create Workflows in its namespace only with the
local `ingestion-pipeline` reference and no service account. The Workflow then runs under the
account of the template, `<release>-workflow`, as a scheduled run does. The
ValidatingAdmissionPolicy limits arguments to the pipeline's instance selectors and resource
settings. It rejects inline templates and other spec overrides. For existing Workflows, the policy
limits this account's updates to suspension, termination, and the observer's stop annotations.

`POST /v1/connectors/{connector}/{source_id}/syncs/{sync_id}/cancel` takes the execution start
timestamp. The service checks the run's tenant, instance, UID, and execution before applying a
resource-version-guarded patch. A queued Workflow terminates immediately. A started Workflow is
suspended while the observer checks the launch receipt and, when there is a confirmed Airbyte job,
stops that job and waits for Airbyte to confirm. If confirmation is still pending ten minutes after
the initial request, the observer terminates the Workflow and records a failed run with Bronze
reason `airbyte_cancellation_timeout`. An unconfirmed Airbyte job may still be running.

### 3.11 Connector instances

A tenant admin lists, adds, changes and deletes the connector instances of the tenant. The tenant
comes from the session. An instance of another tenant answers 404. The full contract is in
[management/SPEC.md](management/SPEC.md), sections 5 to 7.

- **Store.** The `ConnectorStore` trait holds the instances. Its Kubernetes implementation writes the
  Secret `insight-c-<tenant>-<source_id>` in `connector_secrets_namespace`. To find the Secret of one
  instance, it lists the Secrets of the tenant that have this name. When no Secret has this name, it
  lists all Secrets of the tenant and finds the instance by its annotations. Without a cluster or a
  namespace, the routes answer 503.
- **Encoding.** The Secret data has the encoding that reconcile reads from operator Secrets: text as
  is, a number or a boolean as its text, and a list as JSON. Reconcile converts the stored text to
  the type of the connector spec. The vectors in
  `src/ingestion/reconcile-connectors/testdata/connector-secrets.json` prove the round trip.
- **Validation.** Before a write, the service checks the fields against the catalog. A field problem
  answers 400 and names the catalog key. A 21st instance and a change to an operator instance
  answer 409.
- **Source id.** The service generates the source id of a new instance:
  `<connector>-<12 random hex characters>`. A caller cannot choose it, so a create cannot take over
  another instance, an operator instance or the data of a deleted instance.
- **Display name.** A create or a rename to the name of another instance of the same connector in the
  tenant answers 409 with `DISPLAY_NAME_IN_USE`. Only the instances that the API manages count: an
  operator instance reserves no name. The comparison ignores letter case and the spaces at the ends.
  So a create that a client sends again after a lost answer makes no second instance while the first
  one keeps its name. The name is not an idempotency key: after a rename of the first instance, the
  same create makes a second one. The service holds a lock of its process from the read of the names
  to the write. This lock is enough while the chart runs one replica with the `Recreate` strategy.
- **Removed data.** After a delete, reconcile records the removal in
  `ingestion_history.connector_removals` before it deletes an Airbyte or Argo object. The silver
  models leave the rows of a recorded instance out, and one dbt rebuild takes them out of silver and
  gold. The rows stay in bronze and staging. When Insight no longer ships a connector, reconcile only
  marks its removal rebuilt, so its data can count until another rebuild covers the same models. The
  rebuild keeps the rows in `class_git_ci_runs`, `class_git_deployments` and
  `class_git_deployment_events` (`full_refresh=false`), so a custom metric on them still counts the
  rows, but gold does not. A SonarQube instance that an operator adds again with the same `source_id`
  can miss analyses in silver after three copies, until a full refresh. The service reads
  `connector_removals` and does not write it. The instance list and the health answer
  leave out a connector that has a removal record and no Secret that the service can read. A read of
  one instance does not use the record. When the read of the records fails, the service logs a
  warning and shows these connectors. Section 7.2 of the management spec gives the rules.
- **Limits.** A value must be inside the catalog limits of its field. Kubernetes refuses a Secret
  with more than 1 MiB of data. So the service refuses a stored value of more than 64 KiB, a list of
  more than 1000 items, and more than 1 MiB of values in one instance. It also refuses text that
  starts with `[` or `{` and ends with `]` or `}`, because reconcile can read that text as a list or
  an object.
- **Body.** A body must be a JSON object. `PATCH` takes only `application/merge-patch+json` and
  answers 415 to another media type. A merge patch cannot clear the display name or a required field.
- **Revision.** The `ETag` is the quoted Secret `resourceVersion`. A change or a delete needs it in
  `If-Match`: 428 without it, 412 when it is stale.
- **Reconcile run.** After a write, the service waits up to 5 seconds for a slot of the sync action
  semaphore. Then it submits the Workflow `reconcile-<key>-<request id>` of the `reconcile-instance`
  template. The Workflow has the label `app.kubernetes.io/component: connector-reconcile`, because
  Argo does not label a Workflow by its template. Then the service deletes the runs of the instance
  whose name sorts before the new name. A failed delete does not stop the write. The service logs a
  warning, the old run stops at its deadline, and its TTL deletes it. After a write completes, at
  most one run of the instance stays, except a run whose delete failed. A failed submit still
  answers success, with the status `checking`, and the service logs a warning. The reconcile loop
  then applies the change at its next tick.
- **Status.** The pure function `connector_status::decide` is the entry point. It decides the
  condition of each instance, and from it the status and the actions. Its inputs are values: the check of the saved
  `resourceVersion`, the sync job, the pause causes, the latest finished sync of each part, the
  time of the last save and the time of the request. The instance list and the health rows gather
  these values once for the tenant and call the function for each row. The schedule answer, sync
  now, the read, the change and the delete of one instance gather the same values only for that
  instance and its bundled connectors, and call the same row code. For each bundled connector of a row, it calls
  the function again with the check of the row, and with the sync job, the pauses and the latest
  finished sync of the bundled connector. The health rows, the schedule answer and sync now read
  these decisions. Thus no other code decides a status. The gate of sync now, `sync_gate`, accepts
  only when the live sync CronWorkflow is not suspended, no saved pause holds, and the actions hold
  `sync_now`. Sync now reads the saved pauses under the instance lock. The gate of
  resume, `resume_gate`, is the rule that adds `resume` to the actions. Resume calls it with the
  pauses that it reads under the instance lock. Section 7.4 of the management spec gives the rules. A result for
  an older `resourceVersion` never sets the status. The reason of a failed check is cut to 1000
  characters.
- **Pauses.** One query reads the pauses of the tenant from `connector_suspensions`,
  `connector_cutover_pause` and the list of suspended tenants. For one instance, the query reads only
  the rows of the instance and its bundled connectors. A suspended tenant or a legacy pause
  gives the cause `operator`. A cutover gives `upgrade`. A manual pause gives `admin`. The marks
  `settings_unapplied` and `bundle_unapplied` give no cause, so the check result decides the status.
  A mark alone does not permit a resume. When an admin pause also holds, a resume clears the admin
  pause, and the mark keeps the schedule suspended. While `bundle_unapplied` stands after a passed
  check and no pause holds, the status of an instance with a stored Secret is `checking` for at most
  1 hour after the last save. Then it is `failing`, with the reason that the check did not run.
- **Sync job.** Each connector key has its own sync CronWorkflow: the main connector and each
  bundled connector. A key without a CronWorkflow has no `sync_now`, `pause` or `resume` in its
  actions, because each of these gates needs the CronWorkflow. Its status does not change. A
  CronWorkflow with `spec.suspend: true` and no recorded pause gives the cause `operator`.
- **Finished syncs.** One query reads the latest `sync.completed` event with a finished status for
  each instance that the answer lists, and for each bundled connector of it. The query has no row
  limit. A running or a cancelled sync is not a finished sync.
- **Applied revision.** When no result remains for the current `resourceVersion`, the service reads
  the `insight.cyberfabric.com/secret-revision` label of the sync CronWorkflow of the instance. When
  the label has the current `resourceVersion`, the check counts as passed. Reconcile writes this
  label only after the check passed. Thus the status stays correct after the TTL of the ledger
  deletes the result.
- **Reason.** The service does not remove values from the stored reason. If the stored reason is
  empty, the service shows "The connection check failed." Reconcile removes the config values of the
  same `resourceVersion` from the reason before it stores it. Reconcile has the merged config, so it
  knows more values than the Secret holds.
- **Operator instances.** The list also shows, read-only, the instances that health knows and that
  have no Secret. The same function decides their status, and their check counts as passed. The
  list does not show such an instance when one of these signals shows
  that the API made it:
  - The sync CronWorkflow of the instance in the tenant of the caller has the label
    `insight.cyberfabric.com/managed-by: connectors-api`. Reconcile copies this label from the
    Secret, and removes it when a Secret without the label gives the instance. The label stays when
    the run submit after a delete fails.
  - Argo still keeps a reconcile run that the service started for the instance. The service starts
    runs only for the instances that it manages.

  Either signal shows that the API deleted the Secret and that reconcile removes the instance.
- **Reads.** The list reads two Argo lists. Both lists select the tenant label of the caller:
  - the sync CronWorkflows, with their labels and `spec.suspend`;
  - the names and labels of the reconcile runs, by the label
    `app.kubernetes.io/component: connector-reconcile`.

  The read of one instance also selects the label `insight.cyberfabric.com/connector`. For the
  reconcile runs, it selects the main connector and the label `insight.cyberfabric.com/source-id`.
  For the sync CronWorkflows, it selects the main and each bundled connector, and the name of the
  CronWorkflow then identifies the instance. Its ClickHouse reads bind the connector and the source
  id of these keys, and the check result binds the `resourceVersion` of the Secret.
  When a bundled connector has no passed result for this `resourceVersion`, the read looks for a
  Secret of its own. Only an annotation names the connector of such a Secret, and Kubernetes cannot
  select by an annotation. So this step lists the connector Secrets of the tenant.
  Each answer reads the check results before the sync CronWorkflows. Reconcile removes the revision
  label before it records a failure. So an answer never pairs a new failure with an old label.
  The status reads have their own semaphore of 4 permits, apart from the schedule writes. The read
  of one instance waits at most 5 s for a permit. Without a permit, the schedule answer has no
  status and a sync now answers 503.

  Each read gets one page of at most 1000 objects. When a read fails or has more objects, the service
  logs a warning that names the list and the tenant. The list then shows its rows without the signals
  of that read. Thus a row can show `checking`, or a deleted instance can show as an operator
  instance, until the read succeeds again. Without the CronWorkflow list, each key counts as a key
  without a CronWorkflow (`Job::Missing`). So each row shows its status with an empty `actions`
  list, and a sync now answers 409.

  The instance list and the health answer fail as a whole when the Secret list, the pause read or a
  ClickHouse read fails. The read of the removal records is the exception: the service logs its
  failure, and the answer continues without the records. Both give the same status for the same
  failure of the instance list:

  - 503 for a failed read.
  - 500 when Kubernetes refuses the Secret list or the tenant has more than 1000 connector Secrets.
    A retry does not help then.
  - 429 when the ClickHouse quota of the tenant is spent.

  The health answer reads the ledger before the instance list. A failure of that first read answers
  500, or 429 for a spent quota. When its status read fails, the schedule answer has no status, and
  the service logs a warning. A sync now without a status answers 503. A resume reads only the
  admin pause.

## 4. Compose Stand and CI

**Compose** runs the service (the Manage lenses and the stand suite need it) with
`cluster.enabled: false`: `connectors-migrate` and `connectors` in `docker-compose.yml`,
`deploy/compose/connectors-fullauth.yaml`, the database in `deploy/compose/mariadb-init.sql` and,
for existing volumes, in `dev-compose.sh`, the gateway route, `CONNECTORS_PORT`/`CONNECTORS_IMAGE` in
`.env.compose.example`. A save in compose returns 503 with the unavailable cluster connection reason and preserves the previous request. The store branch's fixture
`tests/stand/fixtures/connector-schedules.sql` (configured instances in `ingestion_history`) is
loaded by `dev-compose.sh` so the routes have instances to address.

**Stand tests.** `tests/stand/api/connectors/test_connector_health.py`
(moved from analytics, unchanged assertions); `test_schedules.py` (the store branch's, retargeted:
403, each 400 class, 415, 428, 404, `GET` shape and `ETag`, `PUT`/`DELETE` → 503 with an unchanged row when the cluster is disabled;
412 with the current `ETag`; successful cluster-backed writes preserve revision and tombstone rules);
`tests/stand/api/operations.py` rows for the 401 sweep; `tests/lib/insight_stand/api.py`
(`CONNECTORS_PREFIX`); `tests/generate_schemas.py` target; `tests/lib/insight_stand/coverage.py`
reading the connectors spec too.

**CI registrations.** `src/backend/Cargo.toml` member; `scripts/ci/components.py` entry
(`live_db`, `live_ch`, `include_ignored`, `cover: False`, paths including its `openapi.json`); the logging
bar's two test files; `GEARS_SERVICES` in the identity-resolution helm test;
`.github/workflows/build-images.yml` jobs and their `needs`, `release-helm.yml`,
`.github/workflows/scripts/bump-service-appversions.sh`, `ghcr-cleanup.yml`, `trivy-images.yml`,
`gateway.yml` add-hosts, `e2e-stand.yml` and `scripts/ci/prebuilt_images.py`, `insight-helm.yml`
pytest list. The reconcile branch's CI job (MariaDB + PyMySQL live tests) stays.

**Guards.** OpenAPI drift; the rendered chart references no Secret beyond those the umbrella already
requires plus the hook-created `insight-schedule-db`; one replica with `Recreate`; the service, route
and database always render; the service Role has no verb beyond `get`, `list`, `watch`, `patch` on
CronWorkflows (A4).

## 5. Testing Strategy

Every new test is shown failing against a deliberately broken implementation first.

| Level | Covers |
|---|---|
| Unit (Rust) | validation (store branch, as is), revisions, status (every row of the table), CronWorkflow naming against cases taken from `argo.sh`, identity match, the patch body, tombstone restore from the annotation, live comparisons including manual edits |
| Handler tests | the router over a loopback Kubernetes stub: applied; refused (403, 422, 500), second conflict and successfully fenced unchanged jobs → exact row/job rollback checks and 503; late patches racing both fence outcomes; accepted or unknown patches with unreadable confirmation → saved request and Unavailable; dropped handlers at every locked step → task finishes and releases lock; lost patch response → confirmed success; conflict retried; missing CronWorkflow → `pending`; annotation absent → Put applies and Reset refuses; two saves acquiring the lock in reverse order (the older never wins); live GET after a reverted schedule; summary lists once per request |
| Live MariaDB | the migration whole; the store branch's revision, no-op, removal and storage suites; the view's columns; the lock across connections |
| Live ClickHouse | the moved health suite; the membership read |
| Bash / Python | the reconcile branch's `test_connector_schedule_runs.py` (precedence, failure isolation, dry-run origin), `test_connector_schedule_client.py`, `test_schedule_account.py` (live grant test: the account can read the view and delete schedules with identity-column reads only), `test_schedule_secret.py`, `test_schedule_pass_interleavings.py` minus the acknowledgement cases; new: the `deployment-schedule` annotation renders as valid YAML for every origin; a failed view read changes no CronWorkflow; orphan sweep across sibling and whole-connector removal, recreated rows, connector scope, source-id/no-gc/dry-run exclusions, lock timeout and database-failure retry without blocking resource removal |
| Frontend | the editor, revision and author suites; badges, pending line, 30-second waiting polls, Paused without next runs, and Applied-only toast at the same or a newer revision; only the failed revision is muted on reload; a newer revision becoming Applied raises a toast; loading is neutral and refusal details expand on demand |
| Stand | Section 4 |

**End to end on a local Kubernetes stand** (single node, for example OrbStack, with the harness's mock
source, mock connector and Airbyte fault proxy):

| # | Scenario | Pass when |
|---|---|---|
| E1 | save `*/5 * * * *` for a mock instance in the UI | the pane says `applied`; the CronWorkflow shows it with origin `api` in the save request |
| E2 | run a legacy reconcile pass | the schedule stays; the CronWorkflow carries the `deployment-schedule` annotation |
| E3 | save while a legacy pass is held mid-pass at a proxy barrier, then release it | the pass takes the instance lock and reads the saved value at apply time; the saved schedule stays `applied` |
| E4 | clear the schedule | `inherited` immediately; the descriptor's schedule with origin `descriptor` |
| E5 | remove `patch` from the service Role, save, restore the Role | 503 with the cluster reason and the previous row unchanged; a fresh save after restoring permission applies |
| E6 | let the `*/5` schedule fire | a Workflow runs `ingestion-pipeline`; the Airbyte job succeeds; after the next sweep the health row shows it `succeeded` |
| E7 | inject a failure through the proxy: rewrite the job's `status` to `failed` in `GET /api/public/v1/jobs`; separately `auth_reject` on the mock source | the next sweep records `failed`; the row sorts first and shows it |
| E8 | make the view unreadable (revoke the account's grant), run a legacy pass | no CronWorkflow changes; the pass counts one failure |

## 6. Rollout and Rollback

- Release the lock-aware reconcile path with the schedule API so both writers use the shared lock.
- Put can apply to an existing CronWorkflow before its deployment annotation is present. Reset
  refuses until reconcile records the deployment fallback. A missing CronWorkflow keeps the request
  for its first reconcile apply.
- An older reconcile image can overwrite a saved schedule because it does not take the shared lock.
  Rollback of this writer therefore requires draining saves or accepting that limitation.
- Rolling the whole chart back past the schedule API leaves CronWorkflows on their saved schedules
  until the loop's next pass renders the deployment schedule.

## 7. Phase 2: Reconcile in Rust

- [ ] `p2` - **ID**: `cpt-insightspec-connectors-phase2`

A separate plan, made after schedules ship. The product owner's decisions for it:

| | Decision |
|---|---|
| (a) | Orphan GC is report-only, and the orphan's CronWorkflow is suspended automatically; deletion only through `connectors reconcile --gc-delete` |
| (b) | Decided in version 1: a refused save restores its previous request; a missing CronWorkflow keeps the request for reconcile |
| (c) | Sync history moves to MariaDB through a ClickHouse import plus a delta at every handoff |
| (d) | Grafana reads the service's MariaDB through a MySQL datasource, with a read-only user created by a chart hook |
| (e) | Before an install switches reconcile owner, a shadow dry run there shows an empty plan for 24 hours |

Material carried from the earlier draft, to be re-checked against main when Phase 2 starts:

- **Parity contract.** Port first; only safety fixes in the port (reads that become creates,
  credential-rotation order, backups before every destructive path, GC safety); every other
  difference deferred and listed. A parity oracle — a fake Airbyte and Kubernetes driving today's bash
  and the Rust port, comparing normalised requests and end state — exists before any port code. YAML
  loading matches PyYAML (merge keys resolved depth-first; scalars compared over every shipped
  manifest). cfg-hash matches Python's `json.dumps` defaults, including `ensure_ascii`.
- **Destructive operations.** Every delete of a source, connection or definition is a persisted phase
  machine: quiesce the CronWorkflow and running jobs, export state to MariaDB, delete, create the
  replacement inactive, restore and verify, activate; resumable after a crash or a lost response.
- **Owner switch and handoff.** `connectors.reconcile.owner` (`legacy`, `none`, `service`), changed
  only through a drained handoff run by a pre-install/pre-upgrade/pre-rollback hook that suspends the
  legacy loop and waits for its runs (manual submissions included); two steps to hand back; one
  replica with `Recreate`; live passes run only by the service's loop; install-scoped locks.
- **History.** Shadow writing, a verified import, a read switch gated on it, deltas at each handoff.
- **What version 1 leaves in place for it.** Saved schedules, their view and the precedence rule carry
  over unchanged; Phase 2 replaces the bash reader with the service's own renderer and retires the
  account hook.

## 8. Additional context

The merge patch is fenced by `uid` and `resourceVersion`. The `deployment-schedule` annotation
provides the Reset target. Cluster-disabled installations refuse saves with the previous request unchanged. The summary's `last_observation` is computed from
its own live list, and pending panes poll every 30 seconds until Applied or Default. Only a
transition to Applied at the same or a newer revision raises a success toast, except for the revision muted by a failed save; attribution, newer-revision refetch and 412 reloads
remain part of the editor contract.

**Review findings that still apply to version 1** and where they are handled: one replica with
`Recreate` (§3.7); lock first, then re-read request and identity, before
rendering (§3.4); status from the live CronWorkflow only (§3.1); separate paths are moot (no
descriptions are mounted); the remaining findings concern the reconcile port and are carried into
Phase 2 (§7).

**Not built in version 1.** Reconcile in Rust and everything in Section 7; dbt status;
schedule frequency policy.
