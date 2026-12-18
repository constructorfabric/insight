# Insight umbrella chart

Single canonical unit of delivery for the Insight platform.

See [MCP authentication](../../deploy/MCP_AUTHENTICATION.md) for connection lifetime,
revocation, and upgrade behavior.

For token-authenticated, read-only SQL execution, see the
[SQL query API guide](../../deploy/SQL_QUERY_API.md).

For raw-data ingestion with a personal API token, see the
[raw-data ingest guide](../../deploy/RAW_DATA_INGEST.md).

- **Chart**: `insight`
- **Version**: see `Chart.yaml` → `version`
- **App version**: see `Chart.yaml` → `appVersion` (matches image tags)

## What it contains

The umbrella bundles ONLY the first-party application services. Each is a
local `file://` subchart:

| Component            | Source                                              | Toggle                       | Default |
|----------------------|-----------------------------------------------------|------------------------------|---------|
| Gateway (edge)       | `src/backend/services/gateway/helm`                 | mandatory (no flag)          | on      |
| Authenticator        | `src/backend/services/authenticator/helm`           | mandatory (no flag)          | on      |
| Analytics            | `src/backend/services/analytics/helm`               | mandatory (no flag)          | on      |
| Insight v3 Core      | `src/backend/services/insight-v3-core/helm`         | `global.insightV3Core.deploy` | off     |
| Identity Resolution  | `src/backend/services/identity-resolution/helm`     | `identityResolution.deploy`  | on — the validator refuses `false` |
| Keycloak (broker)    | `src/backend/services/keycloak/helm`                | `keycloak.deploy`            | off — the validator refuses `false`; set it with `keycloakConfig.enabled` |
| Git CLI proxy        | `src/backend/services/git-cli-proxy/helm`           | `gitCliProxy.deploy`         | on      |
| Frontend (SPA)       | `src/frontend/helm`                                 | `frontend.deploy`            | on      |

> Identity Resolution is required: the authenticator's login-bootstrap resolve
> exists only there, so `insight.validate` fails the render when
> `identityResolution.deploy` is false. It is not an OIDC provider.

## What it does NOT contain

| Component                          | Why separate                                          | How to install                              |
|------------------------------------|-------------------------------------------------------|---------------------------------------------|
| ClickHouse / MariaDB / Redis / Redpanda (L2 infra) | Operated independently; shared lifecycle / managed services | Separate releases in `insight-infra` (gitops `make system-*`); the umbrella dials them via `<dep>.host` |
| Airbyte                            | Heavy (10+ pods), its own release cadence             | Separate helm release                       |
| Argo Workflows                     | Cluster-scoped infra, often shared across products    | Separate helm release                       |
| Plugins                            | Runtime-managed via UI (not Helm — see architecture)  | Through platform API                        |

See [`deploy/HELM_DEPLOY.md`](../../deploy/HELM_DEPLOY.md) for the full
external-consumer runbook and [`deploy/gitops/README.md`](../../deploy/gitops/README.md)
for the Makefile-driven deployment pipeline.

## Airbyte sync monitoring

The sync poller waits for Airbyte to report `succeeded`, `failed`, or `cancelled`.
Pending and queued jobs, retries (`incomplete`), and running jobs continue to be monitored
even when their record counters remain unchanged. Airbyte owns job liveness,
retry policy, and maximum duration; the poll pod has no independent job deadline.

`ingestion.airbyteSync.pollIntervalSeconds` controls polling frequency (default
30 seconds). `ingestion.airbyteSync.statusUnreadableThresholdSeconds` bounds
continuous failure to read a recognized job status (default 1800 seconds).
Every readable status resets that timer. On expiry, the poll step fails with
`sync.poll_failed`; the Airbyte job's outcome remains unknown and the job is not
cancelled. Downstream transforms do not run without confirmed sync success.

When upgrading, replace `ingestion.airbyteSync.idleThresholdSeconds` overrides
with `statusUnreadableThresholdSeconds` if an API outage timeout override is
needed. The old idle setting is no longer used. Deploy the chart with its matching
toolbox image because the poller's environment variable also changed.

## Connector sync limits and history

Argo uses one mutex for staging, one for Identity, and one for downstream transformations.
The same mutex protects a writer group on both the Jira and non-Jira paths.

| Setting | Default | Applies to |
| --- | --- | --- |
| `clickhouse.syncUser.username` | `insight_sync` | Dedicated account for Bronze, dbt, the identity seed, and connector checks |
| `clickhouse.syncUser.passwordSecret.name` | `insight-db-creds` | Secret in the release namespace that holds the password |
| `clickhouse.syncUser.passwordSecret.key` | `clickhouse-sync-password` | Password key in that Secret |
| `clickhouse.syncUser.totalMemoryBytes` | 60% of the lowest server limit, when each answering server has a limit | `max_memory_usage_for_user` on each ClickHouse server |
| `clickhouse.syncUser.queryMemoryBytes` | Unset | Optional `max_memory_usage` for each query |

Connectors records Workflow stages and Airbyte job outcomes in MariaDB.
It checks the ClickHouse query log for failure reasons during the first ten minutes after a dbt or identity stage ends.
It records the largest query memory for the attempt after that window.
The lookup allows 60 seconds of clock difference at each end of the stage.
It distinguishes the sync user's total, the query limit, server memory pressure, and a pod killed for memory.
For Bronze, the ClickHouse reason comes from destination failure details in Airbyte.
Set `connectors.runHistory.runsPerInstance` to change the default of 100 runs per connector instance.
The observer removes older completed runs with their stage attempts and waits in batches.
The observer retains the latest successful run. It also retains older active runs until they finish.

The Connectors page shows Bronze, Silver, Identity, and Gold.
The queue distinguishes a writer lock and a wait for cluster capacity.
The lock reason includes the holder when Argo reports it.
A wait shows a warning after three hours.
Connectors stops a Workflow after more than six hours of waiting for a writer lock.
The stop applies before Gold succeeds. The page and elapsed wait time end at Gold.
Connectors records check attempts separately.

### Check Airbyte pod capacity

Bronze checks available CPU and memory on schedulable nodes that match the Airbyte node selector.
The replication pod must tolerate a node's blocking taints before Bronze counts its available capacity.
The trigger checks the initial submission. The poll step checks each resubmission.
A Pending Airbyte job pod delays submission up to `ingestion.airbyteSync.capacityCheck.pendingMaxAgeSeconds`.
The default is 1800 seconds.
The poll step withdraws a job when its first replication pod remains unschedulable for
`ingestion.airbyteSync.capacityCheck.unschedulableSeconds`. The default is 300 seconds.
Keep this threshold, the poll interval (30 seconds by default), and the time for cancellation well below Airbyte's not-started deadline.
Bronze can submit again when a scheduled replication pod of another connection leaves or the next probe is due.
The probe delay starts at the threshold and doubles after each withdrawal, up to 30 minutes.
The capacity check logs the blocking pod's namespace, name, age, and `PodScheduled` reason.
The size check includes matching cordoned and unready nodes and ignores `node.kubernetes.io/*` taints.
It excludes nodes with other `NoSchedule` or `NoExecute` taints that the replication pod does not tolerate.
It subtracts the requests of scheduled DaemonSet and mirror pods that are still active and have no deletion timestamp.
If matching nodes exist and the estimated replication pod cannot fit on any of them, Bronze fails before submission.
The Connectors page shows that the Airbyte pod is too large.
Bronze checks again every 15 seconds when no node matches the selector or when capacity is temporarily unavailable.
Set `ingestion.airbyteSync.capacityCheck.waitLimitSeconds` to limit the wait. The default is 21,600 seconds.
The wait limit applies across all withdrawals of the same sync.
The trigger or poll step stops a queued load at the limit. The Connectors page shows a capacity wait timeout.
The poll step continues to watch an active job after the limit.
The trigger uses `ingestion.airbyteSync.launchUnreadableSeconds` as its outage limit.
The poll step uses `ingestion.airbyteSync.statusUnreadableThresholdSeconds` for this limit.
A sync submission or a capacity check with a recorded wait counts as progress.
The exit log names the operation and the last error.
The Connectors page shows `Waiting for cluster capacity` and includes this interval in queued time.

The trigger and poll steps list nodes and pods directly through the Kubernetes API.
The steps list pods only in `ingestion.airbyteSync.capacityCheck.podNamespaces`.
The defaults are the release namespace and the Airbyte namespace.
Include every namespace whose pods use the eligible nodes, such as the datastore namespace.
The capacity check overestimates free capacity if a namespace is missing.
The size check cannot see DaemonSet pods in namespaces outside `podNamespaces`.

Both steps use the trigger service account to read capacity and write launch marks.
The account has a cluster grant for `get` and `list` on nodes and a `list` grant for pods in each configured namespace.
The steps hold the release's Lease through submission.
The first step that needs the Lease creates it. The chart does not render it, because Argo CD excludes `Lease` objects by default.
The step gives the Lease the release labels and the Helm ownership annotations, so a rollback to an older chart adopts it.
`helm uninstall` keeps the Lease. Delete it after an uninstall: `kubectl delete lease <fullname>-airbyte-capacity -n <namespace>`.
Ingestion requires the `admissionregistration.k8s.io/v1` API for `ValidatingAdmissionPolicy` and its binding.
The chart creates the policy and its `Deny` binding when ingestion templates are enabled and `clusterResources.create` is `true`.
The policy permits a pod to change only the launch annotations on its own Workflow.
A second policy permits the trigger account to create only the release's capacity Lease.
Use Argo v2 pod names for these steps.
Give the deploy account permission to manage the chart's cluster RBAC, admission objects, and Roles and RoleBindings in the configured namespaces.
If the deploy account cannot manage cluster-scoped objects, install them outside the chart ([Cluster-scoped objects](#cluster-scoped-objects)).
Give it the permissions in the roles that the chart creates so Kubernetes permits the deploy account to grant them.
The step releases the Lease when it sees the replication pod or when Airbyte settles the launch without a job.
The step holds the Lease for at most 120 seconds.
Set `ingestion.airbyteSync.capacityCheck.enabled` to `false` to disable this check and its RBAC.

Set `ingestion.airbyteSync.capacityCheck.nodeSelector` to match the Airbyte job pod node selector.
The default selector is empty.
Set `ingestion.airbyteSync.capacityCheck.tolerations` to match the Airbyte job pod tolerations. The default list is empty.
If you set Airbyte's `global.jobs.resources`, set `ingestion.airbyteSync.capacityCheck.requests` to match those pod requests.
Use Kubernetes quantities for each `cpu` and `memory` value.

| Container | Default CPU | Default memory |
| --- | --- | --- |
| Orchestrator | 1 | 2 GiB |
| Source | 1 | 2 GiB |
| Destination | 500m | 1 GiB |
| Init | 1 | 2 GiB |

For the source and destination, the estimate uses each request field from the connection, actor, definition, or chart default, in that order.
For an actor or definition, a sync-specific field takes precedence over its default.
The source default is an estimate for sources with no allocation.
The launch step records the actual replication pod request if it finds the pod within 120 seconds of submission.
A measurement error leaves the request empty and the accepted job continues to polling.

### Confirm an Airbyte launch

The trigger records its launch claim on the Workflow before it calls Airbyte.
A replacement trigger reads the claim and checks for the same launch.
Set `ingestion.airbyteSync.launchConfirmationSeconds` to change the confirmation window.
The default is 600 seconds.
A definitive client error records a rejected launch.
A readable list with no newer job at the end of the window records an unconfirmed launch.
A manual retry can start a new launch as soon as a readable list confirms that the prior job is absent.
Set `ingestion.airbyteSync.launchUnreadableSeconds` to bound confirmation when the job list is unreadable.
The default is 1800 seconds. An unreadable list leaves the launch outcome unknown.
Set `ingestion.airbyteSync.statusUnreadableThresholdSeconds` to limit how long the poll step tolerates an outage.
The poll step applies this limit to its initial Workflow read and to Airbyte job status reads.
The default is 1800 seconds. A permanent credential error stops the poll step immediately.

### Configure connector instance resources

Set install-wide defaults under `ingestion.syncResourceDefaults`. The default map is empty.
Each default uses the same field name as the connector instance API.
A resource save returns HTTP 422 if no matching node has sufficient allocatable CPU and memory.
The size check includes cordoned and unready nodes.
For the Airbyte source, the service also checks the estimated replication pod when the other requests are configured.
If the node list is unreadable, the service logs the error and applies the standard field validation.

HTTP 200 confirms the resource save only. At load time, Bronze checks whether the Airbyte pod can fit in the live cluster.
If the check finds the pod is too large, the load fails immediately with a separate reason on the Connectors page.

| Field | Unit | Applies to |
| --- | --- | --- |
| `airbyte_cpu_millis` | Millicores | Airbyte source container |
| `airbyte_memory_bytes` | Bytes | Airbyte source container |
| `dbt_cpu_millis` | Millicores | Main container of dbt transforms and connector checks |
| `dbt_memory_bytes` | Bytes | Main container of dbt transforms and connector checks |
| `identity_cpu_millis` | Millicores | Main container of the identity seed |
| `identity_memory_bytes` | Bytes | Main container of the identity seed |
| `dbt_query_memory_bytes` | Bytes | Each ClickHouse query from dbt transforms and connector checks |

Reconcile applies the chart defaults to connector Workflows. Admin-saved overrides take precedence.
Use a positive integer for each pod value and at least two bytes for the query limit.
Each pod value sets both the request and the limit for that dimension.
An unset dimension uses the standard resources of its step.
The connectors service and reconcile build the pod patches from the effective settings.
The WorkflowTemplates use `dbt_pod_patch` for transforms and connector checks, and `identity_pod_patch` for the identity seed.

The Airbyte source must serve one connection. A connection-level resource override takes precedence in Airbyte.
The trigger reports any connection overrides and changes the source sync allocation before launch when a size differs.
After both effective sizes are cleared, the next reconcile pass removes the managed source sync allocation.
A launch before that pass can still use the prior source allocation.

The dbt query limit overrides the sync user's per-query default and dbt model limits.
Each absolute spill threshold is half the limit, rounded down. Both spill ratio settings are zero.
The sync user's total memory limit still applies. With no instance or chart query limit, the dbt model settings apply as written.

### Configure the ClickHouse sync user

When Helm generates a sync password, the pre-install or pre-upgrade database job reads a temporary Secret.
Helm removes the temporary Secret after the pre-hook phase.
The migration job and sync workflows read the configured password Secret.

Every installation runs Bronze loads, dbt, the identity seed, and connector checks as the sync user.
Use a distinct username for each stand that shares a ClickHouse server.
With `credentials.autoGenerate: true`, Helm generates the password in the `clickhouse-sync-password` key of `insight-db-creds`.
Helm also copies it into a pre-deploy hook Secret, so the database jobs can create the account before the pods roll.
With `credentials.autoGenerate: false`, add that key to the pre-created `insight-db-creds` before the upgrade.
If Helm finds the Secret and cannot generate the password, a missing or empty key stops the upgrade.
With the default `clickhouse.provisionAccess: true`, the database job creates the account and applies its settings and grants.
With `clickhouse.provisionAccess: false`, create the account and put its password in the key before the upgrade.
Helm refuses to generate a password for an account it does not create.
Analytics, application services, the reconcile sweep, and the independent scheduled data-quality catalog use their existing accounts.

The next reconcile pass updates the sync credentials on the ClickHouse destinations of managed Airbyte connections.
The update preserves the destination ID, connection state, and other destination settings.
For a credential-only update, reconcile checks the host, port, and protocol against the configured warehouse.
Reconcile refuses a credential-only update if the destination uses an SSH tunnel.
Airbyte can share a destination across connections. All connections that use that destination receive the credential change.
Reconcile reads the password and its Secret revision together.
Reconcile records each successful credential write in the release's `reconcile-destinations` ConfigMap.
The record contains only the username, Secret UID, key, and resource version.
Reconcile sends the credentials once per destination when the current revision differs from this record or the record is absent.
A new Secret revision can cause one write even if the password stays the same.

Apply the new password in ClickHouse before the next reconcile pass.
The chart provisioning job does this on upgrade.
After `helm rollback`, run `helm upgrade` again to match the ClickHouse sync password to the Secret.
Bronze loads can fail authentication for up to one reconcile interval, until the next successful pass updates Airbyte.

Without `clickhouse.syncUser.totalMemoryBytes`, the database job reads `max_server_memory_usage` from ClickHouse.
It sets the sync total to 60% of that value, rounded down to whole bytes.
In cluster mode, it uses the smallest value across the replicas that answer, and it stops if none answers.
The job stops if any answering server uses the host memory to set its limit.
Set `clickhouse.syncUser.totalMemoryBytes` if ClickHouse runs without a memory limit.
Give all replicas the same `max_server_memory_usage`, or set `clickhouse.syncUser.totalMemoryBytes`.

Measure query peaks during a representative Jira sync while Analytics runs.
Use the largest applicable dbt model cap for each writer group.
Estimate the sync total with this formula.

```text
concurrent Bronze loads × Bronze query budget
+ staging transform cap + downstream transform cap
+ identity seed cap
+ concurrent check runs × check query budget
```

Keep the total below the server limit minus idle memory and a reserve for Analytics.
The per-user limit applies to the sum of tracked query memory on each server.
Set `clickhouse.syncUser.queryMemoryBytes` to cap ordinary queries at their measured budget.
Model-level caps override that default.
An explicit default sets both spill thresholds to half its value and both ratio settings to zero.
Leave the default unset to retain the server's per-query and spill settings.

### Provision the sync user on an operator-managed ClickHouse server

Set `clickhouse.provisionAccess: false` when the operator manages ClickHouse users.
Use the same username and password in the chart and in ClickHouse.
Replace `insight_sync`, the example password, and `insight` with your account, password, and `clickhouse.database` value.
Replace the example limits with your values.
Remove the per-query limit and the four spill settings if `clickhouse.syncUser.queryMemoryBytes` is unset.
Set each spill threshold to half the per-query limit in bytes, rounded down.
Keep `CREATE DATABASE` on `bronze_*`.
The Airbyte destination sends `CREATE DATABASE IF NOT EXISTS` for its database at the start of each sync.
ClickHouse checks this grant also when the database exists.

```sql
CREATE USER IF NOT EXISTS insight_sync IDENTIFIED WITH sha256_password BY 'example-password';
ALTER USER insight_sync IDENTIFIED WITH sha256_password BY 'example-password'
SETTINGS
    max_memory_usage_for_user = 6000000000 CONST,
    max_memory_usage = 1073741824,
    max_bytes_before_external_group_by = 536870912,
    max_bytes_before_external_sort = 536870912,
    max_bytes_ratio_before_external_group_by = 0,
    max_bytes_ratio_before_external_sort = 0,
    memory_usage_overcommit_max_wait_microseconds = 0;

GRANT CREATE DATABASE, SELECT, INSERT, CREATE TABLE, ALTER TABLE, DROP TABLE, TRUNCATE ON bronze_*.* TO insight_sync;
GRANT SELECT, INSERT, CREATE TABLE, ALTER TABLE, DROP TABLE, CREATE VIEW, DROP VIEW, TRUNCATE ON staging.* TO insight_sync;
GRANT SELECT, INSERT, CREATE TABLE, ALTER TABLE, DROP TABLE, CREATE VIEW, DROP VIEW, TRUNCATE ON silver.* TO insight_sync;
GRANT SELECT, INSERT, CREATE TABLE, ALTER TABLE, DROP TABLE, CREATE VIEW, DROP VIEW, TRUNCATE ON identity.* TO insight_sync;
GRANT SELECT, INSERT, CREATE TABLE, ALTER TABLE, DROP TABLE, CREATE VIEW, DROP VIEW, TRUNCATE ON insight.* TO insight_sync;
GRANT SELECT, INSERT, CREATE TABLE, DROP TABLE ON dbt_test__audit.* TO insight_sync;
REVOKE CREATE DATABASE ON dbt_test__audit.* FROM insight_sync;
GRANT SELECT ON config.* TO insight_sync;
GRANT SELECT ON ingestion_history.sync_events TO insight_sync;
GRANT CREATE TABLE ON config.task_field_roles TO insight_sync;
GRANT CREATE TABLE ON config.task_value_map TO insight_sync;
GRANT CREATE TABLE ON config.field_value_map TO insight_sync;
GRANT CREATE TABLE ON config.field_value_defaults TO insight_sync;
GRANT CREATE TABLE ON config.ai_seat_tier_map TO insight_sync;
GRANT CREATE TABLE ON config.ai_credit_pricing TO insight_sync;
GRANT SELECT ON system.databases TO insight_sync;
GRANT SELECT ON system.tables TO insight_sync;
GRANT SELECT ON system.columns TO insight_sync;
```

Upgrade note (#477): an upgrade does not change the grants of an operator-managed sync user.
Before you upgrade to a release with #477, run this statement for the sync user.
On a cluster, run it on each replica, or once with a replicated user directory.
Without this grant, the data-quality check `assert_ai_invoiced_seats_receive_a_price` stops with Code 497.

```sql
GRANT SELECT ON ingestion_history.sync_events TO insight_sync;
```

On a cluster, apply the same account and grants on every replica.
Use a replicated user directory to apply them once.
Airbyte uses `ON CLUSTER` DDL. dbt reads table metadata through `clusterAllReplicas`.
Before dbt exchanges a rebuilt table into place, it syncs the replica. Without
`SYSTEM SYNC REPLICA`, every dbt table model fails with Code 497 from its second build on.

```sql
GRANT CLUSTER, REMOTE ON *.* TO insight_sync;
GRANT SYSTEM SYNC REPLICA ON staging.* TO insight_sync;
GRANT SYSTEM SYNC REPLICA ON silver.* TO insight_sync;
GRANT SYSTEM SYNC REPLICA ON identity.* TO insight_sync;
GRANT SYSTEM SYNC REPLICA ON insight.* TO insight_sync;
```

### Provision the service users on an operator-managed ClickHouse server

Each service logs in to ClickHouse as its own user. Only the hooks log in as `clickhouse.username`.
With `clickhouse.provisionAccess: false`, create these users before the upgrade.
Use the passwords from the matching `insight-db-creds` keys.
The `bronze_*` grants are wildcard grants, which need ClickHouse 24.10 or later.

| User | Role | `insight-db-creds` key | Service |
|---|---|---|---|
| `presentation` | `presentation_ro` | `clickhouse-presentation-password` | analytics |
| `insight_connectors` | `insight_connectors_ro` | `clickhouse-connectors-password` | connectors |
| `insight_identity` | `insight_identity_rw` | `clickhouse-identity-password` | identity-resolution |
| `insight_reconcile` | `insight_reconcile_rw` | `clickhouse-reconcile-password` | reconcile sweep |
| `insight_v3` | `insight_v3_rw` | `clickhouse-v3-password` | insight-v3-core |
| `insight_v3_reader` | `insight_v3_ro` | `clickhouse-v3-reader-password` | insight-v3-core |

The role grants are in `src/ingestion/scripts/bootstrap-db/<name>-role.sql`: `presentation-role.sql`, `connectors-role.sql`, `identity-role.sql`, `reconcile-role.sql`, `v3-writer-role.sql` and `v3-role.sql`.
Apply each file, then create its user.
Replace `insight` with your `clickhouse.database` value in `presentation-role.sql` and in the connectors grant below.

```sql
GRANT SELECT ON insight.bronze_insert_events TO insight_connectors_ro;

CREATE USER IF NOT EXISTS insight_connectors IDENTIFIED BY 'example-password';
GRANT insight_connectors_ro TO insight_connectors;
ALTER USER insight_connectors DEFAULT ROLE insight_connectors_ro;
```

Create the other users in the same way.
Limit the query log of `insight_connectors_ro` to the sync user, because `system.query_log` holds the query text of every user.
Replace `insight_sync` with your `clickhouse.syncUser.username` value.

```sql
CREATE ROW POLICY OR REPLACE insight_connectors_query_log ON system.query_log
    FOR SELECT USING user = 'insight_sync' TO insight_connectors_ro;
```

On a cluster, also grant `REMOTE ON *.*` to `insight_connectors_ro` and `insight_reconcile_rw`: both read through `clusterAllReplicas`.

## Release name convention

**This chart assumes release name = `insight`.**

Internal DNS references between app services (e.g. `http://insight-analytics:8081`, `http://insight-identity-resolution:8082`) are templated with the `insight-` prefix. Helm subcharts use `{{ .Release.Name }}-{chart-suffix}` for service naming, which produces these exact names when the release is `insight`. (External L2 infra is reached via the explicit `<dep>.host` wiring, not the release-name convention.)

If you install under a different name, override all cross-service URLs in your own values.yaml. Prefer sticking to the convention.

## Install

The published artifact is the normal install path:

```bash
helm upgrade --install insight oci://ghcr.io/hello1101n/charts/insight \
  --version <x.y.z> \
  --namespace insight --create-namespace \
  -f my-values.yaml \
  --wait --timeout 10m
```

The chart creates the `<namespace>-connector-secrets` namespace for connector Secrets, for example `insight-connector-secrets`.
`helm uninstall` keeps this namespace and the connector Secrets in it.
To remove them, delete the namespace after the uninstall.
If the namespace exists before the first install, Helm refuses to take it over until it carries the ownership label and annotations of the release.

Omit `--version` for the latest published release. The full prerequisite list
(Gateway API, OIDC IdP, external L2 systems, required Secrets) is in
[`deploy/HELM_DEPLOY.md`](../../deploy/HELM_DEPLOY.md).

To iterate on the chart from a working copy:

```bash
helm dependency update charts/insight
helm template insight charts/insight --namespace insight   # dry-run render
helm upgrade --install insight charts/insight \
  --namespace insight --create-namespace -f my-values.yaml
```

## Install (production checklist)

Before going to prod:

- [ ] Decide on credentials strategy:
  - **Auto-gen (default):** `credentials.autoGenerate: true` — the umbrella creates `insight-db-creds` with random 24-char passwords on first install and reuses them via `lookup` on every upgrade.
  - **BYO / Constructor Platform:** Create `insight-db-creds` before the first `helm install`. Add `clickhouse-password`, `clickhouse-sync-password`, `mariadb-password`, `mariadb-root-password`, and `redis-password`. A missing or empty key stops the install. Also add one password for each ClickHouse service user: `clickhouse-presentation-password`, `clickhouse-connectors-password`, `clickhouse-identity-password` and `clickhouse-reconcile-password`, plus `clickhouse-v3-password` and `clickhouse-v3-reader-password` when insight-v3-core is deployed. A missing key stops the install, because no service logs in as `clickhouse.username`.
    - Works regardless of `credentials.autoGenerate`: the chart auto-detects BYO via absence of the `app.kubernetes.io/managed-by=Helm` label on the existing Secret and skips its own Secret-template emission, so Helm never tries to take ownership of the customer-managed Secret. No manual labeling required.
    - **Dry run**. `helm install --dry-run=client` skips `lookup` and shows the chart creating `insight-db-creds`.
      Use `helm install --dry-run=server` to check whether Helm finds your Secret.
  - Rendering under a GitOps controller (`helm template`): set `deploymentMode: gitops` and `autoGenerate: false`, and supply the config Secrets out-of-band — the validator refuses `gitops` + `autoGenerate: true`.
- [ ] Turn on the Keycloak broker: `keycloak.deploy: true` and `keycloakConfig.enabled: true`. It is the only sign-in path; the validator refuses a render without it. Register each upstream identity provider under its tenant in the top-level `tenants` value. The chart renders one realm per tenant ([deploy/HELM_DEPLOY.md](../../deploy/HELM_DEPLOY.md)).
- [ ] Configure OIDC under `authenticator.oidc.*`: `issuerUrl` (the broker realm), `clientId`, `redirectUri`, and the client secret via a Secret (never inline in a committed values file).
- [ ] Set `authenticator.oidc.defaultTenantId` — the install's one tenant, a lowercase UUID. Write the same UUID as `tenantId` of the tenant in `tenants`; its realm stamps it as the `tenant_id` claim.
- [ ] Provide `insight-authenticator-signing-keys` (ES256 `current.pem`) — not auto-generated.
- [ ] Attach routes to the shared Gateway: `gateway.route`, `frontend.route` (TLS terminates at the Gateway listener)
- [ ] Bump resources where needed (default `requests` are conservative)
- [ ] Provision the L2 infra (ClickHouse / MariaDB / Redis / Redpanda) out-of-chart and fill `<dep>.host` / `.port` / `.passwordSecret`. App-service URLs follow automatically (resolved by helpers).
- [ ] Set `global.imagePullSecrets` if pulling from a private registry

## Cluster-scoped objects

The chart renders these cluster-scoped objects. All rows except `Namespace` need ingestion templates.
`<fullname>` is the release fullname, and `<namespace>` is the release namespace.

| Kind | Name | Purpose |
| --- | --- | --- |
| `ClusterRole` and `ClusterRoleBinding` | `<fullname>-connectors.<namespace>` | The connectors account reads nodes (`get`, `list`). |
| `ClusterRole` and `ClusterRoleBinding` | `<fullname>-airbyte-capacity.<namespace>` | The Airbyte trigger account reads nodes (`get`, `list`). The capacity check must be enabled. |
| `ValidatingAdmissionPolicy` and binding | `<fullname>-connectors-workflows.<namespace>` | Limits the Workflow writes of the connectors account. |
| `ValidatingAdmissionPolicy` and binding | `<fullname>-airbyte-trigger.<namespace>` | Limits the Workflow writes of the Airbyte launch steps. |
| `ValidatingAdmissionPolicy` and binding | `<fullname>-airbyte-trigger-lease.<namespace>` | Limits the Lease creates of the Airbyte trigger account to the capacity Lease. The capacity check must be enabled. |
| `Namespace` | `<namespace>-connector-secrets` | Holds the connector Secrets. `helm uninstall` keeps it. When `clusterResources.create` is `false`, create this namespace before the install. |

Set `clusterResources.create` to `false` when the deploy account cannot manage cluster-scoped objects.
The chart then renders none of them. All namespaced objects stay the same.

Do not set `clusterResources.create` to `false` without a replacement.
Ingestion cannot read node capacity without the cluster roles.
Without the admission policies, the service accounts can change any Workflow in the namespace.

To install the objects outside the chart:

1. Render the chart with `clusterResources.create` set to `true`.
2. Copy the objects in the table from the output.
3. Apply them with the cluster tooling.
4. Do these steps again after each chart upgrade, because the rules can change.

## Infra wiring

L2 infra (ClickHouse, MariaDB, Redis, Redpanda) is always **external** — deployed out-of-chart as separate releases in `insight-infra` (gitops `make system-*`), or pointed at managed services. The umbrella only carries the wiring it needs to dial them:

- `<dep>.host` is required (the validator / helpers fail fast otherwise). Redpanda uses `<dep>.brokers`.
- `<dep>.port` / `.database` / `.username` as applicable.
- `<dep>.passwordSecret` points at a Secret in the namespace (e.g. `insight-db-creds`) — auto-generated by the umbrella, mirrored by a platform operator, or pre-created (BYO).
- App-service URLs are computed by helpers from `<dep>.host` / `.port`, so no extra overrides are needed.

The umbrella validator (`templates/_helpers.tpl` → `insight.validate`) fails fast on the typical misconfigurations: missing `<dep>.host` / `.brokers`, missing `passwordSecret.{name,key}`, `identityResolution.deploy: false`, incomplete `authenticator.oidc` (e.g. `resolveBy: email` without `identityResolution.rosterSourceType`), and the `gitops` + `autoGenerate: true` combination.

## ClickHouse topology

A clustered ClickHouse needs `Replicated*` table engines and, depending on how
its databases were created, an `ON CLUSTER` clause; a single node needs
neither. Two chart values carry that one decision to every creator in the
release, and they are the one place an operator sets it. Under
`credentials.autoGenerate: false` the chart renders no service Secrets:
`deploy/gitops/scripts/compose-app-secrets.sh` builds them from the same two
`values.yaml` keys, so a flip reaches identity-resolution and v3-core only once
the composer has re-run and the Secrets are re-sealed; until then the two
services hold the old pair and refuse to start against a database whose engine
contradicts it.

- `clickhouse.clusterMode` (bool, default `false`) — created engines replicate.
- `clickhouse.clusterName` (string, default `""`) — the cluster the few
  statements that carry an `ON CLUSTER` clause name: the `CREATE DATABASE`s,
  the bronze heals and migrations, the destination's bronze DDL. Required
  whenever `clusterMode` is on, and `helm template` fails without it:
  replicated DDL that reaches only the node a creator connected to leaves
  every other replica without the relation. Every creator downstream reads
  the pair from this release; the chart check is the earliest, and
  `scripts/lib/ch-topology.sh`, `compose_destination_config.py` and the
  sweep's `ledger.py` refuse the flag without a name again at run time. The
  name is a bare ClickHouse identifier (`^[A-Za-z_][A-Za-z0-9_]*$`,
  `insight.clickhouse.requireNamedCluster`): every creator splices it into
  DDL unquoted. That check is separate from `insight.validate`.

Reading the pair is not the same as emitting a clause, and the table below says
which layer does what. The Rust services emit no `ON CLUSTER` and create no
database: they render a `Replicated*` engine on every table they create and
refuse to start work against a database whose engine contradicts the pair.

The same decision under a different name in each layer:

| Layer | Name | Where |
| --- | --- | --- |
| Chart values | `clickhouse.clusterMode` / `clickhouse.clusterName` | [`values.yaml`](./values.yaml) |
| Chart helpers | `insight.clickhouse.clusterMode` / `insight.clickhouse.clusterName` | [`templates/_helpers.tpl`](./templates/_helpers.tpl) |
| Toolbox jobs | `CLICKHOUSE_CLUSTER_MODE` / `CLICKHOUSE_CLUSTER_NAME` | the `<release>-platform` ConfigMap, the `clickhouse-databases` and `clickhouse-migrate` Jobs (one shared env block, `insight.clickhouse.ddlEnv`), `scripts/lib/ch-topology.sh`, which renders the database engine `create-databases.sh` creates with, expands the `/*@@REPLICATED@@*/` and `/*@@ON_CLUSTER@@*/` markers a numbered migration spells its engine and its cluster clause behind, and refuses a deploy the warehouse cannot serve; and `scripts/lib/ch-exec.sh`, whose every request in cluster mode carries the session settings a replicated warehouse needs (`distributed_ddl_output_mode=throw_only_active`, a 60 s `distributed_ddl_task_timeout`, quorum writes with sequential-consistency reads, `allow_nondeterministic_mutations`, `mutations_sync`/`alter_sync` 2) and a 900 s transport ceiling. The `clickhouse-field-value-map` Job carries the same pair to `scripts/load_field_value_map.py`, whose every request on a cluster carries the quorum writes and sequential-consistency reads its anti-join rests on |
| Reconcile | `RECONCILE_DEST_CLICKHOUSE_CLUSTER_MODE` / `RECONCILE_DEST_CLICKHOUSE_CLUSTER_NAME` | `reconcile-cron.yaml`, consumed by `compose_destination_config.py` as the destination's `use_replicated_engines` / `cluster_name`, and by the sweep's `sweep/ledger.py`, whose every ledger request on a cluster carries quorum writes and sequential-consistency reads, whose identity mutation waits for every replica (`mutations_sync=2`) and whose catalogue read goes through `clusterAllReplicas(<name>, system.tables)` |
| dbt | project var `cluster_mode`, read by the `insight_engine` macro every engine is declared through -- the models', the `on-run-start` hooks' raw DDL and the jira journal's stages; the project-level `+engine` default for a model that declares none; the profile's `cluster:`, `database_engine: Replicated` and `cluster_mode: true` keys and the quorum / mutation / CTE `custom_settings`, all written by the one profile writer. No dbt statement carries `ON CLUSTER`: `database_engine: Replicated` is what keeps the adapter from adding it, and the hooks never render it | `dbt_project.yml`, `dbt/macros/insight_engine.sql`, `scripts/dbt_profiles.py` |
| Rust | `insight_clickhouse::Topology` on `Config.topology`, from `clickhouse_cluster_mode` / `clickhouse_cluster_name` (the name is accepted for the shared contract and unused: a service emits no `ON CLUSTER`), decides the engine family every `insight_clickhouse::Ddl` create renders (`ReplicatedMergeTree`, argument-less, or `MergeTree`), the read-after-write settings a swap needs (only identity-resolution's staging count and watermark take them; v3-core's record inserts and preview reads never read their own write) and the wait every `Client::execute_ddl` makes for the active replicas (`throw_only_active`, 30 s). No service creates a database; `Client::assert_database_topology` refuses a missing one (naming `create-databases.sh`) or one whose engine contradicts the topology | `libs/insight-clickhouse` (`topology.rs`, `ddl.rs`, `consistency.rs`, `coordination.rs`), `insight-v3-core` and `identity-resolution` gear config |

Tests that must know the topology read `CLICKHOUSE_CLUSTER_MODE` /
`CLICKHOUSE_CLUSTER_NAME` from their harness, defaulting to a single node.

Every step that runs dbt — the Argo steps, the gold build, bootstrap, the
sample seeder, the jira transform rig, the data-path harness — takes its
profile body from `src/ingestion/scripts/dbt_profiles.py`, so a step cannot
reach a clustered warehouse with a standalone profile. The engine default is
the one thing that profile cannot carry: dbt-clickhouse resolves `engine` from
the model config alone, so it lives in `dbt_project.yml`.

One statement carries most of the fork: `src/ingestion/scripts/create-databases.sh`
is the only site that creates a ClickHouse database, so the `Replicated`
database engine has exactly one place to appear. Inside such a database every
later DDL is logged in Keeper and replayed on every replica, which is what lets
a creator state a table without naming a cluster. The
`clickhouse-databases` Hook (`pre-install,pre-upgrade`, weight 5) and the
`clickhouse-migrate` Hook (`post-install,post-upgrade`, weight 200) both run
that script; `clickhouse.createDatabases: false` turns the first one off for
a warehouse provisioned out of band. The
roles and grant-less users ride along in the same script, from both Hooks;
`clickhouse.provisionAccess: false` leaves those to the operator while the
databases are still created and checked.

Replaying the DDL is not replicating the rows, though. A table still declares
its own `Replicated*` engine, or it stands on every replica holding whatever
reached the node that answered — which is why the dbt models render a prefix
through `insight_engine` and the numbered migrations spell their engine behind
`/*@@REPLICATED@@*/` — a SQL comment, so the file stays executable unrendered
for the harnesses that apply it against a single node.

What a clustered install needs belongs to the server, not to this release:

- one shard with N replicas. Nothing in this repo creates a `Distributed`
  table; every creator emits `Replicated*` only, so a second shard holds
  nothing Insight writes;
- Keeper, the `{shard}` / `{replica}` macros, and the cluster `clusterName`
  names in every node's `<remote_servers>`, with `internal_replication` true
  and an interserver `<secret>` (the bronze sweep runs on the peers as the
  deploy user);
- SQL-created access stored in Keeper: a `<replicated>` entry in
  `<user_directories>` ahead of any writable `local_directory`. The guard
  counts `type = 'replicated'` rows only, so a local directory listed first
  passes it and still catches every `CREATE ROLE`. Or
  `clickhouse.provisionAccess: false`;
- `clickhouse.host` at a load balancer over the replicas;
- `clickhouse.runMigrations: true`: the post-install Hook is what checks and
  converges the databases on every upgrade;
- a deploy user holding `CREATE DATABASE`, `REMOTE ON *.*` and reads of
  `system.zookeeper`, `system.distributed_ddl_queue`, `system.user_directories`,
  `system.macros` and `system.clusters` (a denied `system.zookeeper` read is
  reported as "no Keeper");
- Airbyte's `destination-clickhouse` at 2.1.29 or later
  (`reconcile-connectors/python/check_destination_version.py`; reconcile
  refuses an older one).

The deploy checks what it can before it creates or grants anything, and each
refusal carries its own remedy:

| Guard | What it reads | Why |
| --- | --- | --- |
| `clusterName` is set and exists | `system.clusters` | every `ON CLUSTER` statement names it; the flag without a name would create a node-local `Replicated` database |
| Keeper is reachable | `system.zookeeper` | the `Replicated` database engine and the DDL queue coordinate through it |
| `{shard}` and `{replica}` are defined | `system.macros` | the database and table engines name them in their Keeper paths |
| access storage is replicated | `system.user_directories` | SQL-created roles and users are otherwise node-local, and authentication through the load balancer succeeds or fails by which replica answers. A warehouse that stores access locally takes no role from this release: create them on every replica yourself and set `clickhouse.provisionAccess: false`, which turns this guard into a note and skips every provisioning script |
| an existing database carries the right engine | `system.databases` | the flag never converts a database that already stands; a standalone deploy is checked in the opposite direction, since it would emit standalone DDL into a `Replicated` database |
| every `Replicated` database has joined every replica | `system.zookeeper` (`<database keeper path>/replicas`, against the host count of `clusterName` in `system.clusters`), `system.distributed_ddl_queue` | a replica that never ran the `CREATE DATABASE` answers empty; one whose `CREATE` is still queued because it was down is a note, not a refusal, and replays it on return |
| every `bronze_*` MergeTree table is `Replicated*` | `system.tables` on every replica (`clusterAllReplicas`) | the destination creates with `IF NOT EXISTS`, so a bronze table from before the flip keeps its plain engine on the one replica that created it; the guard lists each such table with its replica and names the remedy (drop the bronze database `ON CLUSTER` and re-sync, or convert the tables in place along the [conversion runbook](../../docs/operations/CLICKHOUSE-CLUSTER-CONVERSION.md)). The Jira rebuild asserts the same of its source before copying it. This is the one probe that needs every replica up: the one that is down may hold the table. It runs on the peers as the deploy user, which needs `REMOTE ON *.*` and `SHOW` on every `bronze_*` table (a full-access admin has both) and the cluster's `<remote_servers>` entry to carry an interserver `<secret>` |

Bronze is the exception to "no `ON CLUSTER` anywhere else": `bronze_*` is an
Atomic database the Airbyte destination creates, so nothing replays DDL issued
in it, and a heal or migration that creates, drops, renames or exchanges a
table there carries the clause.

The destination also creates its connection-check table with `ON CLUSTER`. In
cluster mode, its `database` is the Atomic `default`, not the Replicated app
database. Set `ingestion.reconcile.destinationDatabase` to use a different
Atomic database. The deploy grants the sync user table access on this
database, because the destination logs in as the sync user.

With a replica down, a deploy does not start: the bronze-engine sweep needs
every replica to answer, since the absent one may hold the table it looks for.
Restore the replica, then deploy. A replica that drops out while a deploy
runs usually fails it, but not through the coordinated DDL: a `CREATE` or
`DROP` waits for the replicas Keeper still counts active
(`throw_only_active`, 60 s per statement from the hooks, 30 s from a service)
and fails only while the departed one is still counted; once its session has
expired, the statement completes on the others and the absent replica
replays its queue on return. The completeness guard notes a `CREATE DATABASE`
only while it is still queued for the inactive host; by the next deploy the
replica must be back anyway, and has usually replayed it. What does fail
outright is every mutation and ALTER, which run with `mutations_sync` /
`alter_sync` 2: ClickHouse waits for an inactive replica for
`replication_wait_for_inactive_replica_timeout` (120 s by default; nothing
here changes it) and then fails the statement as unfinished. So does every
quorum insert, which fails rather than leave one replica with the old rows,
and a heal whose
table probe the balancer could not answer: the hook stops there instead of
skipping the heal as if the table were absent. Nothing is retried around the
absent replica: restore it and re-run the deploy, which is idempotent. The
two hook Jobs carry an `activeDeadlineSeconds` sized from those ceilings.

A two-replica cluster loses its quorum writes during a replica restart:
`insert_quorum = auto` is a majority, and the majority of two is both, so
each connector sync's dbt build, the deploy hook's heals, the field-value-map
seed, the reconcile sweep's ledger writes and the persons sync fail until the
replica is back. The destination's bronze writes,
`insight-v3-core`'s dataset records and analytics' usage events carry no
quorum and keep landing. Three replicas tolerate one down.

Flipping the values converts nothing that already stands: an existing
standalone install moving to a cluster converts its databases and bronze
tables to the replicated engines first, along the
[conversion runbook](../../docs/operations/CLICKHOUSE-CLUSTER-CONVERSION.md)
(`src/ingestion/scripts/convert-database-to-cluster.sh`, one database at a
time, on the node that holds it), and the guards above refuse the deploy
until it has — in both directions, so the way back is in the runbook too.
[`cluster-mode.yml`](../../.github/workflows/cluster-mode.yml) runs four legs
in the merge queue (umbrella check "Cluster rig"): a standalone leg; a
replicated leg that runs the full deploy hook, a connector's bronze and its
dbt build twice on a two-replica warehouse and compares every node; a
warm-upgrade leg that upgrades a warm installation on that warehouse; and a
conversion leg that executes the runbook on a standalone install made on one
of the replicas. The standalone and replicated legs also deploy what the
warehouse must refuse: the flag the wrong way round, a plain bronze table from
before the flip, a replica down. Its rig
([`src/ingestion/tests/cluster-rig`](../../src/ingestion/tests/cluster-rig/README.md))
also spells out what a clustered ClickHouse must provide before Insight installs
onto it.

## Values reference

See comments in [`values.yaml`](./values.yaml) — every block is documented inline.

Key groups:

- `credentials.deploymentMode` / `credentials.autoGenerate` — who owns the generated Secrets (`helm` with lookup-based reuse, or `gitops` with out-of-band Secrets)
- `clusterResources.create` — whether the chart renders its cluster-scoped objects, see [Cluster-scoped objects](#cluster-scoped-objects)
- `global.*` — cluster-wide defaults (pull secrets, storage class, `observability.logs.{level,format}`, `observability.otlp.endpoint`)
- `<dep>.host` / `<dep>.port` / `<dep>.passwordSecret` (Redpanda: `<dep>.brokers`) — external-infra wiring for ClickHouse, MariaDB, Redis, Redpanda
- `gateway` / `authenticator` / `analytics` — **mandatory** app services (no deploy flag; the gateway is the single entrance and the product is one unit)
- `global.insightV3Core.deploy` + `insightV3Core.*` — insight-v3-core, off by default; the same flag drops the gateway's v3 routes and the `insight_v3_ro` ClickHouse role, which reads every table so that an install without the assistant does not carry it. Turning the flag off on a running install strips that role's grants; the role and its user are left standing, since the deploy did not create the identity
- `authenticator.oidc.*` — OIDC upstream, login-resolution mode (`resolveBy: external_id | email`) and `defaultTenantId`, the install's tenant
- `identityResolution.*` — identity-resolution service (must stay deployed; `rosterSourceType` for email-mode logins)
- `keycloak.deploy` + `keycloakConfig.*` — the in-stack identity broker and its realms-as-code hook; `tenants` renders one realm per tenant, with its identity providers (`admins` feeds the `identity-resolution-seed-admins` hook Job, which grants each admin the `admin` role)
- `clickhouse.clusterMode` / `clickhouse.clusterName` — warehouse topology, see [ClickHouse topology](#clickhouse-topology)
- `clickhouse.createDatabases` — whether the pre-install Hook creates the release's ClickHouse databases. `false` is for a warehouse provisioned out of band: the post-install Hook converges them only with `clickhouse.runMigrations: true` and `ingestion.toolboxImage` set, and on a fresh install with v3-core deployed its pre-install migrate Job (weight 10) asserts `insight_datasets` before that Hook runs, so the install fails unless the database already stands (see [ClickHouse topology](#clickhouse-topology))
- `clickhouse.provisionAccess` — whether the release provisions the ClickHouse roles and grant-less users beside them; `false` leaves access to the operator (a cluster without a replicated user directory)
- `clickhouse.syncUser.*` — [credentials and memory limits for connector syncs](#configure-the-clickhouse-sync-user)
- `global.clickhouseQuery.{timeoutSecs,maxThreads,maxMemoryBytes}` — the bounds of each ClickHouse query from analytics, connectors, identity-resolution and insight-v3-core. A key left out keeps the `insight-clickhouse` default: 30 s, 4 threads, 1.5 GiB. A service's own `clickhouseQuery` overrides the global value
- `clickhouse.fieldValueMap.*` — insert-only seed of operator-authored `config.field_value_map` / `config.field_value_defaults` rows from a TSV ConfigMap (post-upgrade hook, weight 300)
- `gitCliProxy.*`, `frontend.*` — optional services, on by default
- `ingestion.templates.enabled` — whether to ship Argo WorkflowTemplates; requires Argo CRDs to be present in the cluster

## Operations

```bash
# Status
helm -n insight status insight
kubectl -n insight get pods -l app.kubernetes.io/part-of=insight

# Upgrade (new appVersion → update image tags via -f values.yaml)
helm upgrade insight charts/insight -n insight -f my-values.yaml

# Rollback
helm -n insight rollback insight <REVISION>

# Uninstall (does NOT delete PVCs for stateful components — cleanup manually)
helm -n insight uninstall insight
kubectl -n insight delete pvc -l app.kubernetes.io/part-of=insight
```

An upgrade from a release older than the ClickHouse upgrade floor stops in the
`clickhouse-migrate` Hook before any migration runs and names the release to
deploy first ([upgrade floor](../../docs/operations/CLICKHOUSE-UPGRADE-FLOOR.md)).

## Publishing

Publishing is automated: the `publish-chart` job in
[`.github/workflows/build-images.yml`](../../.github/workflows/build-images.yml)
packages the umbrella and pushes it to
`oci://ghcr.io/hello1101n/charts/insight` on every push to `main` and
`release-*`, then commits the `version`/`appVersion` bump back to the branch.
Do not push chart packages by hand.
