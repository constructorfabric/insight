# reconcile-connectors

Single entrypoint for the Airbyte connector reconcile loop.

## Usage

```
bash src/ingestion/reconcile-connectors/main.sh [adopt | reconcile (default)]
                                                [--tenant <id>]
                                                [--connector <name>]
                                                [--source-id <id>]
                                                [--dry-run]
                                                [--no-gc]
                                                [--no-sync-trigger]
```

## Folder map

```
src/ingestion/reconcile-connectors/
├── main.sh                  CLI dispatch
├── lib/                     sourceable libs (no top-level CLI)
├── python/                  pure-python helpers (CLI via argparse)
│   ├── connector_removals.py  the record of removed instances, and its rebuild
│   └── sweep/               the sync-history sweep (reads stdin, not argv)
└── templates/               Argo/K8s YAML templates
```

## The Bronze destination

Reconcile resolves the `Clickhouse` destination definition by name, so an
installation runs whatever `airbyte/destination-clickhouse` version its Airbyte
carries. Below the minimum named in `python/check_destination_version.py`
(2.1.29, the release that added `use_replicated_engines` / `cluster_name`) the
tick refuses rather than creating the destination, and the log line says which
version was found. Pinning the definition instead would fight the operator's
own Airbyte upgrades.

`RECONCILE_DESTINATION_ID` hands that destination's configuration to whoever
set it and skips the lookup; the version floor still applies, because the
catalogues reconcile hands over run on that destination either way.

## Connector settings

A connector descriptor can list non-secret source config fields under
`settings.fields`. For such a connector, reconcile reads the settings ConfigMap
of each instance. The ConfigMap has the label `app.kubernetes.io/part-of=insight`
and the same two annotations as the Secret: `insight.cyberfabric.com/connector`
and `insight.cyberfabric.com/source-id`. Reconcile reads a ConfigMap only for
the tenant in its `insight.cyberfabric.com/tenant` label. A ConfigMap without
that label belongs to the install tenant only.

Reconcile adds the `data` fields of the ConfigMap to the source config and to the
cfg-hash (`python/connector_settings.py`). A changed ConfigMap moves the cfg-hash,
so the next tick updates the source and starts a sync. An instance without a
ConfigMap keeps its cfg-hash.

The chart renders the settings ConfigMaps from `ingestion.reconcile.connectorSettings`.
Helm deletes a ConfigMap when its entry leaves the values.

Reconcile refuses a ConfigMap with a field that `settings.fields` does not list,
a field that the Secret or the platform also sets, a tenant label that is not a
UUID, or a second ConfigMap for the same instance. The source then stays as it is, and the run counts the instance
as failed.

## Tenants

Each connector Secret holds its tenant in the `insight.cyberfabric.com/tenant`
label. The value is a UUID. Reconcile reads each tenant, from a label,
`INSIGHT_TENANT_ID` or `--tenant`, in one form: lowercase, with hyphens. A Secret
in the app namespace (`INSIGHT_NAMESPACE`) with no label belongs to the install
tenant, `INSIGHT_TENANT_ID`. The migration of the legacy Secrets (#4451) removes
this rule. The run stops when `INSIGHT_TENANT_ID` is empty or is not a UUID.

Reconcile logs a WARN for every other Secret without a valid label and does not
apply it. That Secret can be of any tenant. So in that run, no tenant removes an
instance of its connector.

The `insight.cyberfabric.com/connector` and `insight.cyberfabric.com/source-id`
annotations of a Secret must be slugs: 1 to 64 lowercase letters, digits and
hyphens, with no hyphen at the start or the end. Reconcile skips a Secret with
another connector value. It holds a Secret with another source id in the same
way as a Secret without a valid label.

Two Secrets of one tenant can claim the same instance. Reconcile then logs an
ERROR that names the Secrets and does not reconcile that tenant in that run.
The other tenants continue.

A connector whose descriptor sets `secret.from_connector` runs on the Secrets of
that main connector. It can also have a Secret of its own. When both Secrets give
the same instance, reconcile uses the connector's own Secret and logs a WARN that
names both Secrets. After the own Secret is deleted, the Secret of the main
connector gives the instance.

A run reconciles each tenant in turn: the tenants of the Secrets and the install
tenant. A tenant pass sees only the instances of its own Secrets and the
Airbyte sources whose `insight_tenant_id` is that tenant. It prunes only inside
the tenant. Before it deletes a CronWorkflow by name, it reads the tenant label
of that CronWorkflow and skips a CronWorkflow of another tenant. Before it
applies a CronWorkflow by name, it reads the same label. When the CronWorkflow
belongs to another tenant, the pass does not apply it and logs an ERROR for the
instance. A tenant pass
that fails or stops does not stop the passes of the other tenants.

`--tenant` limits the run to one tenant. Two tenants can have the same connector
and source id, so `--source-id` without `--tenant` names the instance of the
install tenant.

A run with `--connector` and `--source-id` changes only that instance and the
other connectors that run on the same Secret with the same source id. It handles
the named instance first. When no
Secret names the instance, the run deletes its sources, their connections and
its sync CronWorkflow. It also deletes the instance with the same source id of
each connector that uses the Secret of this connector (`secret.from_connector`). The API starts this run after it deletes the Secret. The
run removes the instance also when its tenant has no Secret left.

All tenants share one Airbyte source definition for each connector. A definition
that must move to another image repository moves only in a full run: once,
before the tenant passes. The migration deletes the source of every tenant, and
each tenant pass then creates its own source again. A run with `--tenant`,
`--connector` or `--source-id` does not migrate a definition. It logs a WARN and
skips that connector.

Before a run lists the Secrets, it reads the namespace object of
`CONNECTOR_SECRETS_NAMESPACE`. The list of a namespace that does not exist
answers with no Secret. A namespace that does not exist can also answer 403,
because its Role went with it. So when the namespace is missing or not
readable, the run logs one ERROR with the field `namespace` and changes
nothing.

A full run whose listing holds no connector Secret reads the Airbyte sources.
When one of them belongs to a connector of this build, or the read fails, the
run logs an ERROR with the fields `namespace` and `owned_sources`, removes
nothing and exits with code 2. The field `owned_sources` holds the names of
those sources, or `null` when the read failed. A run for one instance does not
do this check, so it removes the instance after the delete of its last Secret.

To remove such an instance on purpose, do one of these steps:

- Run reconcile for that instance by hand:
  `bash src/ingestion/reconcile-connectors/main.sh reconcile --tenant <tenant> --connector <connector> --source-id <source_id>`.
- Delete its source in Airbyte. Reconcile does not see this removal, so the data
  of the instance still counts in analytics.

A full run does not reconcile a tenant that no Secret names, and does not delete
its objects. When the last Secret of a tenant is deleted, only the run for that
instance removes them. The one exception is an instance that the connectors API
made. Its Secret carries the label
`insight.cyberfabric.com/managed-by: connectors-api`, and reconcile copies this
label to the sync CronWorkflow of the instance. When a Secret without the label
gives the instance, reconcile removes the label. A full run removes such an
instance as the run for that instance does. So a full run removes what a failed
run left after the delete of the last Secret of a tenant.

Before a pass deletes the objects of an instance, it takes the instance lock and
reads the Secrets again. When a Secret names the instance now, the pass keeps
the instance. So a tick that read the Secrets before a run for one instance
created its objects does not delete them.

Sources and connections are named `{connector}-{source_id}-{tenant}` and
`{connector}-{source_id}-{tenant}-conn`. The sync CronWorkflow is named
`{connector}-{key}-sync`. The `key` is the first 20 hex characters of the SHA-256
of `{tenant}/{connector}/{source_id}`. The labels of the CronWorkflow hold the
full tenant, connector and source id. `testdata/object-names.json` holds the
test vectors of this rule. Each source holds its
tenant in `insight_tenant_id`, which every connector spec requires. The removal
passes (cascade, removed instances, orphan GC) skip a source of another tenant.
A source with no `insight_tenant_id` stops the pass, and the pass deletes nothing.
`tests/live` proves that a neighbour tenant does not change these objects.

An earlier release named the sync CronWorkflow differently. When reconcile
applies the CronWorkflow under the current name, it deletes the CronWorkflow of
each earlier name, together with its Workflows. If a Workflow of that
CronWorkflow runs, reconcile suspends the CronWorkflow and adds the annotation
`insight.cyberfabric.com/retired`. The Workflow continues until it ends. The
first reconcile run after that deletes the CronWorkflow and its Workflows.

The new CronWorkflow keeps the
`insight.cyberfabric.com/airbyte-resources-managed` annotation of the earlier
one. If an operator paused the earlier one, the new one stays paused. Reconcile
reads that pause before it suspends the earlier one, and it does not read the
suspend of a retired CronWorkflow as a pause. Without the schedules database,
reconcile creates the new CronWorkflow with `spec.suspend: true` and does not
apply it, so the next apply keeps the pause.

### The data of a removed instance

Before reconcile deletes the first object of an instance, it writes a row to
`ingestion_history.connector_removals`. This is true for each removal: the prune,
the removal of a connector with no Secret, and the run for one instance. When the
write fails, reconcile deletes nothing, counts a failure, and tries again at the
next tick. The silver models leave out the rows of each recorded instance. The
rows stay in bronze and staging.

After the last tenant, the run starts one Workflow of the WorkflowTemplate
`connector-removal-rebuild` for all removals that wait. The annotation
`insight.cyberfabric.com/removals` of the Workflow names them. While a rebuild
runs, reconcile starts no other one. A later tick reads the finished Workflow and
sets `rebuilt_at` in the removal rows. After a failed rebuild, a full tick logs an
ERROR, counts a failure, and starts a new one after 1 hour. Each further failure
doubles the wait, up to 24 hours. A removal that no failed rebuild took does not
wait. A run for one instance logs a WARN and counts no failure. The Grafana alert
`insight-connector-removal-not-rebuilt` fires when a removal waits for more than 6
hours. To start a rebuild sooner, correct the cause and delete the failed
`connector-removal-rebuild` Workflows. Reconcile leaves a connector that Insight
no longer ships out of the rebuild, and sets `rebuilt_at`. `--no-sync-trigger`
also skips the rebuild, and the next run without the option starts it.

Each pass that configures an instance takes its removal record back. When that
write fails, the pass continues, counts a failure, and tries again at the next tick.

Two removals write no record, so analytics still counts the data. Reconcile logs a
WARN for a source whose name holds no instance. It also removes the sources of a
connector that Insight no longer ships.

The writes use `RECONCILE_SWEEP_CLICKHOUSE_USERNAME` and
`RECONCILE_SWEEP_CLICKHOUSE_PASSWORD`. A run without them removes no instance.

### A tenant change

Reconcile does not support a change of the tenant of a Secret or of
`INSIGHT_TENANT_ID`. It creates new objects for the new tenant and does not
change the objects of the former tenant. The CronWorkflows of the former tenant
continue to sync. Each reconcile run logs a WARN for every CronWorkflow of a
tenant that the run does not reconcile. An instance that the connectors API made
is the exception: when no Secret names its tenant, a full run removes it.

To change the tenant of an install:

1. Delete the CronWorkflows of the former tenant:
   `kubectl -n <namespace> delete cronworkflows -l insight.cyberfabric.com/tenant=<former>`.
2. In Airbyte, delete the sources whose names end with `-<former>`. Airbyte
   deletes their connections and sync state.
3. Set the new tenant and run reconcile. The new connections read all data again.
4. The bronze rows of the former tenant stay. Delete them by hand if necessary.

The run also logs a WARN for a CronWorkflow whose tenant label is not a UUID.
Reconcile does not change that CronWorkflow.

### The run for one instance

After the connectors service writes a connector Secret, it submits the
WorkflowTemplate `reconcile-instance` for that instance. The run reads the
`resourceVersion` of the Secret, and then asks Airbyte to check the merged
config. Airbyte checks a config only before the instance has a connection and
when its config hash changed. The check stops after 5 minutes. The check runs
before the instance lock, because it changes nothing.

All tenants share one source definition for each connector and the ClickHouse
destination. A run that finds no definition takes the lock
`#definition/<connector>` and looks again before it creates one. A migration
of a definition deletes and creates it under the same lock. The run resolves
the destination under the lock `#destination/<name>`, and each call under this
lock stops after 60 seconds. A run writes the tags of a connection under the
lock `#tags/<workspace>`. Under this lock it also deletes each `cfg-hash:<hex>`
and `catalog:<hex>` tag that no connection carries, because an Airbyte workspace
holds at most 100 tags. Reconcile deletes no other tag. It deletes unused tags
only when the schedule database is configured, because there is no lock without
it. The run deletes them before and after it writes the tags. Each time, the
deletes stop after 15 seconds, and one delete stops after 5 seconds. The next tag
write tries to delete the tags that stay. When no tag is free, the run logs an
ERROR and fails. When the next run also fails, delete a tag in Airbyte.
These locks use the lease of the instance lock, with a key that names no tenant.
A run takes such a lock under no lock or under the instance lock, and takes no
other lock while it holds it. When the lock of the destination or of the tags is
busy, the run ends without a result, as for a busy instance lock. The next tick
writes the tags. A run that published the definition and refreshed the catalog
submits its sync before it ends.

Under the lock, the run reads the Secret again. When the `resourceVersion`
changed, the run stops without a result. A run that does not get the lock in
60 seconds also stops without a result. Otherwise the run writes one result
row for the instance to `ingestion_history.sync_events`, with the
`resourceVersion` in `secret_revision`:

- `connector.configured` when the check passed and the provisioning succeeded.
- `connector.check_failed` with the `reason` when the check or the provisioning
  failed. After a failed check, the run changes nothing in Airbyte. The `reason`
  is a fixed sentence or the message of the connector.

  The `reason` is the message of the connector without a change, cut to 1000
  characters. When the answer has `jobInfo.succeeded: false`, the message comes
  from Airbyte and not from the connector, so the `reason` is "The connection
  check failed." When the message holds a piece of a secret value, the `reason`
  is the same sentence. A piece is 8 characters in a row of a secret
  value, or all of a secret value of 4 to 7 characters. The run also looks for
  a piece in the escaped, URL-quoted, HTML, hex and base64 forms of the
  message, in any case and in the NFKC form. The run examines only the first
  2000 characters of the message. Before the check, the run removes each NUL
  character and the outer whitespace of the message, because the shell and the
  ledger remove them. So the stored text is the checked text.

  A plain value is the value of a field that the spec of the definition lists
  without `airbyte_secret: true`. Each other config value is a secret value.
  This includes each value inside a secret field, and each value of a field
  whose name the spec does not list anywhere.

  The run reads this spec from Airbyte before it composes the config, once for
  each definition. This read stops after 30 seconds. When the read fails, the run logs an ERROR with
  the `definition_id` and records no result. The next tick reads the spec
  again. When the spec answer is unreadable, or the spec marks no field, each
  config value is a secret value.

  A Secret value is a string. An empty value is an absent value, so the config
  does not get its key. When the spec gives a direct property the type
  `integer`, `number` or `boolean`, and does not also allow `string`, the run
  converts the value to that type. The check and the source in Airbyte get the
  converted value. A value that holds a JSON list or object becomes that value
  when the type is `array` or `object`, when the key has no type, or when the
  spec is unreadable. A `string` value stays a text. A `number` value has the JSON form, without a
  leading zero, and is finite. When a value does not convert, the run records
  `connector.check_failed` with a reason that names the field and not the
  value, for example "The field page_size needs a whole number." The config
  hash comes from the Secret data, so the conversion does not change it.

  The log line of a failed write of the ClickHouse destination uses the same
  rule. Its secret values are the ClickHouse password and the Airbyte token.

When Airbyte answers the check call with a 4xx status, the run records a
failed check with the reason "The connection check failed." It logs a WARN with
the status in the field `http_status`.
The statuses 401, 403, 408 and 429 are faults of the call, not of the settings.
For these the run records no result, as for a 5xx status.

When Airbyte gives no answer or another status than 200, the run writes no
result. It logs an ERROR with the status in the field `http_status`. The
revision label stays off the CronWorkflow, so the next tick checks the instance
again.

An instance syncs only on saved settings that reconcile applied. So before the
run writes a `connector.check_failed` row, it suspends the sync schedule of the
instance. This applies to a failed check, a failed provisioning and a refused
Secret. The run suspends each sync CronWorkflow of the instance with the labels
of its tenant and connector and its `insight_source_id` parameter, also one
with an earlier name. When the suspension fails, the run writes no row, and the
next tick tries again. The mark of this suspension is the column
`settings_unapplied` of `connector_suspensions`, so a manual pause stays
separate. A later run that needs no check, or whose check passes, clears the
mark before it provisions the instance. The apply of the CronWorkflow then
resumes it, unless another suspension holds it. Without the schedule database,
the run does not suspend the CronWorkflow.

A connector and the bundled connectors that run on its Secret stop together.
After the last instance of a tenant pass, the run compares the instances with
the same Secret and source id. When one of them has the `settings_unapplied`
mark, the run suspends the sync CronWorkflows of the others. The mark of this
suspension is the column `bundle_unapplied`. When no other instance has the
`settings_unapplied` mark, the run clears `bundle_unapplied`. Then the
CronWorkflow resumes, unless another suspension holds it. When a change fails,
the run logs an ERROR. When the mark is not saved, the next tick compares the
instances again. When the mark is saved but the patch of the CronWorkflow
failed, the schedule changes at the next apply of that part, which reads the
mark. A tick does not apply a part when a step before the apply stops it, for
example a busy lock, a used-up check budget or a failed catalog refresh.

After a `connector.configured` row, the run writes the `resourceVersion` to the
label `insight.cyberfabric.com/secret-revision` of the sync CronWorkflow. A
failure removes the label. A tick writes a result row only for an instance whose
label differs from the `resourceVersion` of its Secret, or whose run failed. So
the tick checks a failed config again every 15 minutes.

A tick starts no new check after its checks took 270 seconds. The tick logs a
WARN that names the instance whose check used up this budget. The walk of a tick
starts at a different instance each quarter hour, and keeps the instances of one
tenant together. So with N instances, each instance is the first in the walk at
least once in N + 5 ticks of the default schedule. In the pass of a tenant, the
instances with the `settings_unapplied` mark come last, in an order that
changes each tick. So an instance without a result gets its check before a
failed instance can use up the budget, and one slow failed instance does not
hold back the other failed instances. When the read of the marks fails, the
pass logs a WARN and keeps the order of the walk. The tenants keep the order of
the walk, so a failed instance of an earlier tenant can still come before a new
instance of a later tenant. A run for one instance always checks.

## The sync-history sweep

The tick's last layer copies the mover's account of every sync into
`ingestion_history.sync_events`, which is what the Connector health page reads.
`lib/sweep.sh` gathers — connector to connection map, token — and
`python3 -m sweep` plans and writes.

The sweep writes no row for a connector of a tenant in `INSIGHT_SUSPENDED_TENANTS`.
The tenant delete removes the rows of a suspended tenant, and a new row stays after it.

Each `connector.configured` row carries `schedules`, `schedule_timezone`,
`schedule_origin` and `schedule_suspended` from its live CronWorkflow's
`spec.schedules`, `spec.timezone`, `insight.cyberfabric.com/schedule-origin`
annotation and `spec.suspend`. The sweep lists connector
CronWorkflows once per tick and matches each instance by its tenant, connector
and source-id labels.
Missing or unreadable CronWorkflows leave the expressions, timezone and origin empty;
absent timezone and origin fields are empty too. Suspension defaults to false when absent,
unreadable or missing. These values are never recomputed from desired inputs.

Reconcile writes `spec.timezone: UTC` on every connector CronWorkflow, so the
recorded cron expressions read in UTC. A CronWorkflow applied before this change
may lack a timezone; the sweep records it as empty, meaning controller time.

It cannot fail a tick: `sweep_run` always returns 0, so a broken recorder costs
the page its freshness and costs reconciliation nothing. It adds no environment
of its own, reusing the `RECONCILE_DEST_CLICKHOUSE_*` credentials the Bronze
destination already needs.

Spec: `docs/components/backend/connectors/specs/connector-health`.

## Environment variables

| Var | Default | Purpose |
|-----|---------|---------|
| AIRBYTE_API_URL | — | Airbyte server URL (in-cluster) |
| INSIGHT_NAMESPACE | `insight` | Namespace for K8s Secrets + CronWorkflows |
| CONNECTOR_SECRETS_NAMESPACE | — (required) | Namespace of the connector Secrets that the connectors service writes. Reconcile does not start without it. The chart sets `<namespace>-connector-secrets`, named after the app namespace |
| INSIGHT_RECONCILE_TOKEN_TTL | `600` | Airbyte API token cache TTL (seconds) |
| RECONCILE_RUN_ID | — | Correlation id stamped on every log line (the chart injects the workflow pod name) |
| RECONCILE_DEST_CLICKHOUSE_CLUSTER_MODE | `false` | Warehouse topology (`clickhouse.clusterMode`): `compose_destination_config.py` sets the destination's `use_replicated_engines`; the sweep's `ledger.py` then writes with quorum session settings and reads the catalogue through `clusterAllReplicas` |
| RECONCILE_DEST_CLICKHOUSE_CLUSTER_NAME | — | The cluster the destination's `ON CLUSTER` and the sweep's `clusterAllReplicas` name; required when `_CLUSTER_MODE` is on, refused empty |

## Logging

Structured JSON to stdout, one object per line (`lib/log.sh`): fields
`ts`, `level`, `component:"reconcile"`, `msg`, optional `event`, `run_id`
and `tenant_id`. A line written in a tenant pass carries the tenant of that
pass. Every other line carries the install tenant (`INSIGHT_TENANT_ID`). The
cluster's log collector (Alloy → Loki) is the durable destination — there is no
file/PVC logging anymore.

Lifecycle events, emitted on EVERY run (including no-op ticks, so a
missing event means the loop did not run):

- `reconcile.started`  — subcommand, dry_run, tenant and connector scope
- `reconcile.completed` — status, changes, errors, duration_ms
- `reconcile.failed`   — abnormal abort (set -e path), exit_code

Find one tick in Loki: `{namespace="insight"} | json | run_id="<pod>"`.

## Connector schedules

The chart runs reconcile with `ingestion.templates.enabled: true` and supplies
the schedule database environment. Reconcile and adopt read one complete
snapshot per pass from the connectors service's MariaDB database (configured by
`connectors.databaseName`, default `connectors`). The frozen
`connector_schedule_requests_v3` view supplies `insight_tenant_id`, `connector`,
`source_id`, `revision`, `crons` and `resources`, including empty-array clears.
Reconcile reads only the rows of `INSIGHT_TENANT_ID`. The exact
`(connector, source_id)` pair selects a request in that tenant. Precedence is nonempty request → Secret annotation → descriptor
schedule → `0 0 * * *`. Without the schedule database environment, no database is
read and the deployment schedule applies.

Configure `CONNECTOR_SCHEDULES_DB_HOST`, `CONNECTOR_SCHEDULES_DB_NAME`,
`CONNECTOR_SCHEDULES_DB_USER` and `CONNECTOR_SCHEDULES_DB_PASSWORD` through the
environment or each setting's `_FILE` variant. `CONNECTOR_SCHEDULES_DB_PORT`
defaults to 3306. Credentials never enter process arguments or diagnostic messages.
`RECONCILE_LOCK_TIMEOUT_SECS` makes the wait for a busy instance lock
shorter than 60 seconds. The tests use it. Do not set it in a deployment.
PyMySQL uses a five-second connection timeout, fifteen-second socket timeouts,
a ten-second statement limit and a 10,000-row/four-MiB snapshot limit. Any bad
row refuses the entire snapshot.

A failed snapshot applies no CronWorkflow, continues other work, still deletes
removed instances and fails the pass. A failed Secret or descriptor read stops
that instance's schedule application. Dry runs read requests and report the
selected origin without applying anything.

Every rendered CronWorkflow records the annotation > descriptor > default result
in `insight.cyberfabric.com/deployment-schedule`: a JSON object with `origin` and
`crons`, encoded as a quoted YAML scalar. This remains the deployment fallback
when a saved schedule wins with origin `api`. The connectors service uses it to
restore the deployment schedule when an admin clears a request.

Immediately before each live apply, `python/apply_connector_schedule.py` takes
`GET_LOCK(SHA2(CONCAT(DATABASE(), '/', '<tenant>/<connector>/<source_id>'), 256), 60)` on the
connectors database, reads that instance's saved schedule freshly, renders the
final schedule fields and invokes `kubectl apply`. One process holds that database
connection until apply completes, then releases the lock on that connection. These apply
and delete connections use a 65-second read timeout and a 61-second statement limit so the
sixty-second lock wait can finish. Lock query results are fully consumed before the next query.
The schedule API uses the identical lock, so saves and reconcile applies serialize.
The initial snapshot supplies dry-run reporting; live applies use the locked read.
Full passes, `--connector`/`--source-id` runs and adopt share this path.

Each eligible live pass reads the Secret annotations afresh, independently of
descriptors, then runs `python/sweep_connector_schedules.py` to delete every saved
`(connector, source_id)` no Secret names. A Secret keeps its row when this build does not ship its connector
or cannot parse its descriptor. The sweep covers sibling removals, whole removed
connectors, and rows a save recreated after resource deletion. Each deletion uses
`python/delete_connector_schedule.py` under the shared instance lock. A missing
row succeeds. A failed delete names its connector and source id in the structured
log. A lock timeout or database failure counts a failure; the next pass
retries from the remaining rows. `--connector` limits this sweep to that connector;
`--source-id`, `--no-gc` and dry runs delete no saved rows. An unreadable Secret
plan stops the pass before any sweep; a failed sweep-time Secret read skips
deletion and counts a failure. A sweep-time listing without a Secret also skips
deletion and counts a failure: the pass runs only when the listing of the tick
held a Secret. After successful cleanup, a returning
instance uses the deployment schedule and revision zero.

Resource pruning and whole-connector removal proceed even when the schedule
database is unreachable. A failed schedule read prevents schedule application,
while removed sources and sync jobs can still be deleted. After a successful
apply or delete, a failed lock release is logged and preserves the operation's
result; closing the connection releases the lock.

A refused API save restores the previous request and reports that the schedule
was not changed. For a timeout or server error, confirming the previous schedule
is followed by a metadata-only merge patch fenced by that read's resourceVersion.
Its fresh `insight.cyberfabric.com/schedule-fence` annotation advances the version,
preventing a late schedule patch from landing after rollback. A conflict or failed
fence keeps the request and reads again to report Applied, Waiting or Unavailable.
An unreadable confirmation also keeps the request and reports Unavailable.
Put needs no deployment annotation, while Reset requires it on an existing job.

API saves bound each Kubernetes call to three seconds (at most ten calls). They
allow five seconds for a slot, one for the lock's pool acquisition, one for the
lock-key query, six for `GET_LOCK` (five seconds waiting), and one for release.
Each repository call has a two-second client deadline, including acquisition.
The shared pool has a one-second acquisition timeout and a one-second session
statement limit; `GET_LOCK` alone overrides the latter to six seconds. Together
these bound post-membership save I/O to 52 seconds. Pool exhaustion before any
write returns the same not-changed, try-again response as a busy instance. The
in-process gateway uses a 60-second request timeout; its cancellation leaves the owned save task running
with its request tracing span through confirmation and release.

The dedicated MariaDB account has a default role with SELECT on
`<connectors.databaseName>.connector_schedule_requests_v3`, DELETE on
`<connectors.databaseName>.connector_schedules` and column-level SELECT on
`insight_tenant_id`, `connector` and `source_id` for the delete predicate. The grant check accepts only
this set; the deploy hook adds missing grants to a compatible existing role.
The chart hook at weight 15 provisions the account after
the connectors service's migration hook at weight 10. Its default username is
`insight_schedule_<connectors.databaseName>`; names above 80 characters use a
stable hash suffix. `global.connectorSchedules.database.username` overrides it.
Installations sharing a MariaDB server must use distinct connectors databases.
The hook refuses an existing account or role with incompatible grants and never
resets an existing password or revokes privileges. It reuses the Secret, or saves
generated credentials before creating the account so retries use the same
password. Upgrading a hook-managed Secret with an older username saves the new
username and a fresh password, leaving the older account untouched. Supplied
Secrets are preserved. Both the hook and reconcile environment are absent when
the service is disabled. Operators supply no additional password.
