# Runbook -- A hosted Insight install with many tenants

This runbook is for the operator of one Insight install that serves more than
one tenant. Each tenant is one customer. The operator does all tenant work
with Helm values and cluster access. There is no tenant admin UI and no tenant
database: the chart value `tenants` is the tenant registry.

The runbook links to the sections of
[`deploy/HELM_DEPLOY.md`](../../deploy/HELM_DEPLOY.md) and
[`deploy/gitops/README.md`](../../deploy/gitops/README.md) that hold the
details. It does not copy them. Read a linked section before you do its step.

Contents:

1. [Words in this runbook](#words-in-this-runbook)
2. [Install the first tenant](#install-the-first-tenant)
3. [DNS and wildcard TLS](#dns-and-wildcard-tls)
4. [Features that must stay off](#features-that-must-stay-off)
5. [Add a tenant](#add-a-tenant)
6. [Add a connector for a tenant](#add-a-connector-for-a-tenant)
7. [Read the data of one tenant again](#read-the-data-of-one-tenant-again)
8. [Suspend a tenant](#suspend-a-tenant)
9. [Delete a tenant](#delete-a-tenant)
10. [Quotas and rate limits](#quotas-and-rate-limits)
11. [Audit](#audit)
12. [Tenant settings](#tenant-settings)
13. [Backup and restore](#backup-and-restore)
14. [Known limits](#known-limits)
15. [Upgrade notes](#upgrade-notes)
16. [Tests of tenant isolation](#tests-of-tenant-isolation)

## Words in this runbook

- **Tenant**: one entry in `tenants`. It has a UUID (`tenantId`), one
  Keycloak realm (`realm`) and one host (`host`).
- **Install tenant**: the tenant in `authenticator.oidc.defaultTenantId`.
  It is also an entry in `tenants`. Do not change it after the first sync.
- **Tenant host**: the hostname on which the users of a tenant sign in, for
  example `acme.insight.example`. The Host of a request selects the tenant.

## Install the first tenant

Install the chart with one tenant, the install tenant. Do the steps of
[`deploy/HELM_DEPLOY.md`](../../deploy/HELM_DEPLOY.md), or of
[`deploy/gitops/README.md`](../../deploy/gitops/README.md) for a GitOps
install. Use these values for a hosted install:

- Set `host` of the tenant to a tenant host, not to a shared host. For
  example `acme.insight.example`.
- Add the wildcard of the tenant hosts to the routes. See
  [DNS and wildcard TLS](#dns-and-wildcard-tls).
- Keep the features in [Features that must stay off](#features-that-must-stay-off)
  off.

Then verify the install with "Step 5 — Verify the install" of
[`deploy/HELM_DEPLOY.md`](../../deploy/HELM_DEPLOY.md#step-5--verify-the-install).

## DNS and wildcard TLS

All tenant hosts share one Gateway, one gateway route and one Keycloak route.
Read "One host per tenant" in
[`deploy/gitops/README.md`](../../deploy/gitops/README.md#one-host-per-tenant)
first. In short:

1. Add a DNS record for `*.insight.example` that points to the Gateway.
2. Give the `https` listener of the shared Gateway a certificate for
   `*.insight.example`. A wildcard certificate needs a DNS-01 issuer.
3. Set `gateway.route.hosts` and `keycloak.route.hosts` to
   `["*.insight.example"]`.
4. Make sure that each tenant host resolves inside the cluster too. The
   authenticator reads the discovery document of each tenant realm on the
   tenant host.

With a wildcard, a new tenant needs no DNS, certificate or route change. The
render fails when a tenant host is not a hostname of `gateway.route` or
`keycloak.route`.

## Features that must stay off

Keep these values off in an install with more than one tenant. The chart
refuses the first three: the render fails and names the value. The chart does
not refuse the last two: check them yourself before each deploy.
insight-v3-core (`global.insightV3Core.deploy`) and its MCP tools can stay on:
every read and write of v3 keeps to the tenant of the caller (#4379).

| Value | Chart refuses | Why |
|---|---|---|
| `global.sqlApi.enabled: false` | Yes | The SQL explorer and the SQL API run raw SQL with no tenant filter. One tenant can read the rows of all tenants (#4378). |
| `global.mcp.querySql: false` | Yes | The MCP tool `query_sql` runs raw SQL with no tenant filter (#4590). With `global.mcp.enabled: true`, the MCP server then serves only the v3 tools. The chart refuses an MCP server with no tool set (#4593). |
| `analytics.v3.alerts.enabled: false` | Yes | An alert destination belongs to the install, not to a tenant. An admin of one tenant can send the metric rows of that tenant to the channel of another tenant (#4777). |
| `authenticator.overrideEnabled: false` | No | View-as (`/auth/login?__override=`) is for dev and demo stands only. |
| `authenticator.tokenLoginEnabled: false` | No | Token sign-in is for stand smoke tests only. |

## Add a tenant

This procedure adds tenant B beside the tenants that exist. It changes no
other tenant. You need:

- a lowercase UUID for the tenant:
  `uuidgen | tr '[:upper:]' '[:lower:]'`;
- a realm name, for example `beta`: lowercase letters, digits and dashes;
- a tenant host under the wildcard, for example `beta.insight.example`;
- one identity provider (IdP) of the customer, for example Entra ID;
- the IdP subject of each first admin. With Entra ID and `idpSubClaim: oid`,
  this is the object ID of the user, not `sub`. Get it from the
  administrator of the IdP.

Do these steps:

1. Register the broker with the IdP of the tenant. Do the steps of
   "Register the broker with your identity provider" in
   [`deploy/HELM_DEPLOY.md`](../../deploy/HELM_DEPLOY.md#register-the-broker-with-your-identity-provider),
   with the tenant host and realm of tenant B. The redirect URI is
   `https://beta.insight.example/kc/realms/beta/broker/<alias>/endpoint`
   when `keycloak.hostname` has the path `/kc`.
2. Put the client ID and the client secret of the IdP in the Secret
   `insight-keycloak-config`. Use names that are unique to the tenant, for
   example `BETA_ENTRA_CLIENT_ID` and `BETA_ENTRA_CLIENT_SECRET`. In a GitOps
   install, seal them as "Secret management" in
   [`deploy/gitops/README.md`](../../deploy/gitops/README.md#secret-management)
   tells.
3. Add the tenant to `tenants`. Keep the entries of the other tenants as they
   are:

   ```yaml
   tenants:
     - realm: acme                       # the tenant that exists; no change
       # ...
     - realm: beta
       tenantId: 6c1f9a2e-0000-4000-8000-00000000000b
       host: beta.insight.example
       displayName: Beta
       identityProviders:
         - alias: entra
           displayName: Microsoft Entra ID
           providerId: oidc
           idpSubClaim: oid
           sourceType: ms-entra
           externalIdClaim: idp_sub
           config:
             issuer: https://login.microsoftonline.com/<tid>/v2.0
             authorizationUrl: https://login.microsoftonline.com/<tid>/oauth2/v2.0/authorize
             tokenUrl: https://login.microsoftonline.com/<tid>/oauth2/v2.0/token
             jwksUrl: https://login.microsoftonline.com/<tid>/discovery/v2.0/keys
             useJwksUrl: "true"
             validateSignature: "true"
             clientId: $(env:BETA_ENTRA_CLIENT_ID)
             clientSecret: $(env:BETA_ENTRA_CLIENT_SECRET)
       admins:
         - idp: entra
           externalId: 3f2a1b4c-0000-4000-8000-000000000000  # the oid of the first admin
   ```

   The comment above `tenants` in
   [`charts/insight/values.yaml`](../../charts/insight/values.yaml) explains
   each key. The `sourceType` is the source type that the HR or directory
   connector of the tenant writes. Do not write `$(env:...)` in a YAML
   comment: the Keycloak config Job substitutes comments too.

   When insight-v3-core has a scoring service key
   (`analytics.v3.serviceKey.secret`), add
   the tenant to `authenticator.serviceTokens.services.insight-v3.tenants`
   too. The nightly scoring asks for a service token of each tenant, and the
   authenticator refuses a token for a tenant that is not in this list. The
   chart refuses the render when the list does not have every tenant.
4. Optional: give the tenant its own client secret for the authenticator.
   Set `clientSecretEnv` on the tenant, put the secret in
   `insight-keycloak-config`, and add the variable to
   `authenticator.extraEnv`. "One host per tenant" in
   [`deploy/gitops/README.md`](../../deploy/gitops/README.md#one-host-per-tenant)
   shows the `extraEnv` entry. Without `clientSecretEnv`, the tenant uses
   `INSIGHT_AUTHENTICATOR_CLIENT_SECRET`.
5. Optional: set `authenticator.oidc.provisionOnLogin: true`. Read
   [Known limits](#known-limits) first: without it, only the first admins of
   tenant B can sign in. Before you set it, know these facts:
   - The value is one key for the install, not a key of tenant B. It
     changes the sign-in of every tenant.
   - The chart refuses the value when `identityResolution.deploy` is
     `false`.
   - The chart refuses the value when `authenticator.oidc.resolveBy` is
     `email`.
6. Deploy (`helm upgrade`, or `make deploy` in a GitOps install).

The deploy does these things:

- The Keycloak config Job creates the realm `beta` with the IdP.
- The authenticator gets the host `beta.insight.example` in its host map and
  restarts.
- A hook Job gives each admin in `admins` a person and the `admin` role in
  tenant B only.

Verify the tenant:

1. Open `https://beta.insight.example`. The login page of the realm `beta`
   opens.
2. Sign in as a first admin. Insight opens, and the admin sees the admin
   pages.
3. Open `https://beta.insight.example/auth/me`. The `tenant_id` is the UUID of
   tenant B, and `roles` has `admin`.
4. Copy the value of the cookie `__Host-sid` from the browser. Send it to the
   host of another tenant. The answer must be `401`:

   ```sh
   curl -s -o /dev/null -w '%{http_code}\n' \
     -H 'Cookie: __Host-sid=<value>' https://acme.insight.example/auth/me
   ```

5. If a step fails, do these checks:
   - Get the realm. The answer must be `200`:
     `curl -s -o /dev/null -w '%{http_code}\n' https://beta.insight.example/kc/realms/beta/.well-known/openid-configuration`.
   - Read the Keycloak log of the sign-in:
     `kubectl -n insight logs -l app.kubernetes.io/name=keycloak --tail=200`.
   - Read the log of the admin seed:
     `kubectl -n insight logs job/<release>-identity-resolution-seed-admins`.
   - Read the log of the Keycloak config Job:
     `kubectl -n insight logs job/<release>-keycloak-config`. Helm deletes
     this Job when it succeeds, and Kubernetes deletes a failed Job after
     600 seconds. Thus the log is available only for 10 minutes after a
     failed deploy.

To give tenant B its data, add its connectors. See
[Add a connector for a tenant](#add-a-connector-for-a-tenant).

## Add a connector for a tenant

A connector Secret holds its tenant in the label
`insight.cyberfabric.com/tenant`. Put the Secret in the namespace
`<namespace>-connector-secrets`, for example `insight-connector-secrets`. The
chart creates this namespace.

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: beta-jira-main
  namespace: insight-connector-secrets
  labels:
    app.kubernetes.io/part-of: insight
    insight.cyberfabric.com/tenant: 6c1f9a2e-0000-4000-8000-00000000000b
  annotations:
    insight.cyberfabric.com/connector: jira
    insight.cyberfabric.com/source-id: jira-main
type: Opaque
stringData:
  jira_instance_url: "https://example.atlassian.net"
  jira_email:        "svc@example.com"
  jira_api_token:    "CHANGE_ME"
```

- Write the tenant UUID in lowercase, with hyphens.
- Two tenants can use the same connector and source id. Reconcile keeps them
  apart by the tenant.
- Reconcile does not apply a Secret without a valid tenant label in this
  namespace. It logs a WARN.
- A Secret in the app namespace with no tenant label belongs to the install
  tenant. Do not use this rule for a new Secret: put the label on each Secret.
- Do not change the tenant label of a Secret. Reconcile does not support it.
  Read "A tenant change" in
  [`src/ingestion/reconcile-connectors/README.md`](../../src/ingestion/reconcile-connectors/README.md#a-tenant-change).

The reconcile loop runs every 15 minutes (`ingestion.reconcile.schedule`). It creates the Airbyte source
`{connector}-{source_id}-{tenant}`, its connection and a sync CronWorkflow with
the tenant label. To see the CronWorkflows of a tenant:

```sh
kubectl -n insight get cronworkflows -l insight.cyberfabric.com/tenant=<tenant>
```

[`deploy/CONNECTORS.md`](../../deploy/CONNECTORS.md) has a Secret example for
each connector. "Tenants" in
[`src/ingestion/reconcile-connectors/README.md`](../../src/ingestion/reconcile-connectors/README.md#tenants)
gives the full rules.

## Read the data of one tenant again

Do not use **Clear data** or **Refresh streams** in Airbyte. All tenants share
one bronze table for each stream. These actions delete or replace the rows of
all tenants in that table.

To read the data of one connector instance of one tenant again, remove the
sync state of its connection only:

1. Find the source of the instance in Airbyte. Its name is
   `{connector}-{source_id}-{tenant}`. For the Secret above, the name is
   `jira-jira-main-` followed by the UUID of tenant B.
2. Make sure that no sync of the instance runs. Its CronWorkflow is named
   `{connector}-<key>-sync` and has the labels of the tenant, connector and
   source id.
3. Delete this source in Airbyte. Airbyte deletes its connection and the sync
   state of the connection. The bronze rows stay.
4. Wait for the next reconcile run, or start one now:
   `argo -n insight submit --from cronwf/<release>-reconcile-loop`.
   Reconcile creates the source and the connection again, with no state.
5. The next sync reads all data of the instance again. The other tenants and
   the other instances do not change.

The bronze rows of the earlier syncs stay. To read all connectors of a tenant
again, do the steps for each source whose name ends with `-<tenant>`.

## Suspend a tenant

Set `suspended: true` on the tenant in `tenants` and deploy. The data stays.
Users of the tenant cannot sign in, and the connector schedules of the tenant
pause. The other tenants do not change. Read "Suspend a tenant" in
[`deploy/gitops/README.md`](../../deploy/gitops/README.md#suspend-a-tenant)
for the details and for resume.

## Delete a tenant

The tenant delete removes every ClickHouse and MariaDB row of one suspended
tenant, the insight-v3-core tables and datasets included (#4481). It also
removes the insight-v3-core jobs of the tenant from Redis (#4697):

- the alert checks of the tenant (queue `insight-v3-alerts-evaluate`);
- the queued alert notifications of the tenant (`insight-v3-alerts-deliver`);
- the nightly scoring run of the tenant (`insight-v3-scoring-nightly`).

The rows and the jobs of the other tenants stay. When a worker runs a job of
the tenant, the delete waits up to 10 minutes and removes the job when the
worker ends it. When a worker still runs the job after 10 minutes, the delete
fails. Run it again. Rows that the job writes before it ends are deleted too.
A suspended tenant gets no nightly scoring run, so insight-v3-core does not
add the run again.

Jobs from an insight-v3-core release before #4646 have no tenant in their
ids, so the delete keeps them. insight-v3-core removes their schedulers
itself. Their finished records stay until newer jobs replace them.

In an install with more than one tenant, the delete refuses to run, and
changes nothing, when a relation in `presentation` with no tenant column
holds rows (#4390). The delete cannot separate the tenants in it. A relation
with a filled `insight_tenant_id` column does not block the delete. So create
each blocking relation again with that column, and run the delete again. Drop
a relation only when no other tenant needs its rows: a drop deletes the rows
of every tenant.

To stop the service for a tenant now, keep the tenant suspended. See
[Suspend a tenant](#suspend-a-tenant).

Do not remove the entry of the tenant from `tenants` while its connector
Secrets, CronWorkflows or Airbyte sources stay. Keep the tenant suspended
until the runbook step that deletes them is done. When you remove the entry
too early, these things occur:

- The suspend stops. Reconcile finds the tenants from the labels of the
  connector Secrets, not from `tenants`. Thus it syncs the connectors of the
  tenant again.
- The authenticator removes the host of the tenant from its host map. Its
  users cannot sign in.
- The data, the Keycloak realm, the Airbyte objects and the CronWorkflows of
  the tenant stay.

For the steps, read "Delete the data of a tenant" in
[`deploy/gitops/README.md`](../../deploy/gitops/README.md#delete-the-data-of-a-tenant).
The delete keeps no export. It does not remove the Keycloak realm, the Airbyte
objects, the CronWorkflows or the other Redis keys of the tenant, for example
the authenticator sessions.

## Quotas and rate limits

Two limits protect the tenants from each other. Both are per install: each
tenant gets the same limit.

- **ClickHouse read quota** `clickhouse.tenantQuota`: a read of one tenant
  spends the bucket of that tenant, across the services. A refused read gets
  HTTP 429 with `Retry-After`. It is off by default. The comment above
  `tenantQuota` in
  [`charts/insight/values.yaml`](../../charts/insight/values.yaml) tells how
  to set the limits.
- **Gateway rate limit** `gateway.gateway.tenantRateLimit`
  (`requestsPerSecond: 100`, `burst: 200` by default): requests per second
  of one tenant on one gateway pod. More requests get 429. The install-wide
  limit is the number of gateway replicas times `requestsPerSecond`.
  `requestsPerSecond: 0` turns the limit off.

## Audit

The authenticator, identity-resolution, connectors and analytics send audit
events to the Redpanda topic `insight.audit.events`. Each event has a
`tenant_id`, and the message key is the tenant. No consumer reads the topic,
and there is no read API.

- `audit.topicRetentionMs` and `audit.topicReplicationFactor` apply only when
  the first producer creates the topic. To change a topic that exists, use
  `rpk topic alter-config`.
- Keep the events for 7 days or more: the topic is the only copy of the
  events. The default retention is 7 days. A topic that an earlier release
  created keeps 1 day. Set 7 days on it:
  `rpk topic alter-config insight.audit.events --set retention.ms=604800000`.
- On a cluster with three brokers or more, set
  `audit.topicReplicationFactor` to 3 before the first deploy.
- [`docs/components/backend/audit/AUDIT-EVENTS.md`](../components/backend/audit/AUDIT-EVENTS.md)
  lists the events and the fields.

## Tenant settings

`tenants[].settings` overrides some install values for one tenant: tenant
metrics, AI assist and the navigation of the SPA. `displayName` is the title
of the browser tab. Read "The tenant realm" in
[`deploy/HELM_DEPLOY.md`](../../deploy/HELM_DEPLOY.md#the-tenant-realm) for the
keys.

- A change of `displayName` or `frontend` restarts the authenticator.
- A change of the analytics keys does not restart analytics on the Helm path.
  Run `kubectl -n insight rollout restart deploy/<release>-analytics`.
- `frontend.nav.hide` is not an access control. The API still serves a
  hidden zone.

## Backup and restore

There is no backup and restore procedure for Insight. This runbook does not
give one. Do not restore one tenant from a backup of the install: the
ClickHouse and MariaDB tables hold the rows of all tenants.

## Known limits

- **Persons of a tenant other than the install tenant.** The persons-seed step
  of the ingestion pipeline seeds only the install tenant (#4487). In another
  tenant, a person exists only when one of these is true:
  - the person is in `tenants[].admins`;
  - `authenticator.oidc.provisionOnLogin` is `true`, and a connector of the
    tenant saw the account of the person. The person then gets a record at
    the first sign-in.
- **Tenant of ingestion pods.** The sync, dbt, identity-seed and data quality
  pods carry the install tenant in the label `insight.cyberfabric.com/tenant`
  and in `INSIGHT_TENANT_ID`. This is also true for a sync of another tenant.
  So the Loki label `tenant_id` of these pods is the install tenant. Use the
  CronWorkflow labels or the Airbyte source name to find the tenant of a sync.
- **One MCP issuer.** MCP OAuth works per tenant host, but the `iss` of an MCP
  token is the one issuer of the install.

## Upgrade notes

- **One MCP server (#4593).** One MCP server in analytics serves `query_sql`
  at `/mcp` and the v3 tools at `/mcp/v3`. The chart refuses
  `global.mcp.enabled` when the server has no tool set: turn on
  `global.mcp.querySql` or `global.insightV3Core.deploy`. In an install with
  more than one tenant, `global.mcp.querySql` is refused: set it to `false`,
  and the server serves only the v3 tools.
- **Features that read every tenant (#4589).** After this upgrade, the render
  of an install with more than one tenant fails when `global.sqlApi.enabled`
  or `global.mcp.querySql` with `global.mcp.enabled` is on. Turn these values
  off before the upgrade. See
  [Features that must stay off](#features-that-must-stay-off).
- **insight-v3-core with more than one tenant (#4379).** The chart no longer
  refuses `global.insightV3Core.deploy` in an install with more than one
  tenant. It refuses `analytics.v3.alerts.enabled` there until each alert
  destination belongs to one tenant (#4777).
- **Host check of sessions and tokens (#4424).** From umbrella 0.7.271, the
  authenticator refuses a session or an API token of one tenant on the host of
  another tenant. The gateway sends the Host to the authenticator for this
  check. Deploy the gateway and the authenticator in the same upgrade. The
  umbrella chart does this.
- **MCP clients.** After this upgrade, the `aud` of an MCP token is the
  resource on the tenant host. MCP clients of an install with tenant hosts
  must authorize again.

## Tests of tenant isolation

These tests check that one tenant cannot read, write or change the data of
another tenant. Use them to examine an install or a release.

| Test | What it checks | Where it runs |
|---|---|---|
| [`tests/datapath/metrics/tenancy/`](../../tests/datapath/metrics/tenancy/) | Each gold metric family of a tenant beside a neighbour tenant with the same source, account and issue IDs | `tenancy` shard of [`e2e-bronze-to-api.yml`](../../.github/workflows/e2e-bronze-to-api.yml), in the release run |
| [`tests/stand/api/tenancy/`](../../tests/stand/api/tenancy/) | API reads of a second tenant with twin persons on the compose stand | Compose stand, nightly or on dispatch ([`e2e-stand.yml`](../../.github/workflows/e2e-stand.yml)) |
| [`two-tenant-transform.yml`](../../.github/workflows/two-tenant-transform.yml) | dbt models of the AI, collaboration, wiki, git (GitLab, GitHub, Bitbucket Cloud, GitHub directory), HR (Active Directory, BambooHR, Entra) and quality (Compass, Allure) connectors, and the warehouse suite: silver unions, identity and gold, with two tenants | Pull requests that change these connectors, silver, identity or gold |
| [`authenticator/tests/e2e_hostmap.rs`](../../src/backend/services/authenticator/tests/e2e_hostmap.rs) and the gateway e2e | Sign-in, sessions and API tokens of one tenant on the host of another tenant | [`authenticator.yml`](../../.github/workflows/authenticator.yml) and [`gateway.yml`](../../.github/workflows/gateway.yml) |
