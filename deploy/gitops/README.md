# Insight GitOps

The real deployment surface for [Insight](https://github.com/constructorfabric/insight)
on Kubernetes. The umbrella Helm chart is published from the public
Insight repo to `oci://ghcr.io/constructorfabric/charts/insight` per
merge to `main`; this directory holds everything else — values
overlays, sealed-secret manifests, the Makefile, and a few helper
scripts.

The bundled `local` env (sandbox) doubles as a starter template for
new envs: copy `environments/local/inventory.yaml.template` into a new
env directory, fill in `kubeContext` + the rest, swap the
`scripts/secret-fetch.sh` stub for your password-manager integration
when you go past sandbox, and you have a working gitops setup.

> Below is the operator-facing summary; the linked docs go deeper into
> rationale (DESIGN, PRD, ADR).

## Connector schedule requests

With `ingestion.templates.enabled: true`, reconcile runs and reads schedule
requests from the connectors service's MariaDB database with its own account.

The provisioning hook creates the schedule-account Secret at runtime in both Helm
and GitOps modes, using a cryptographically random password. Upgrades reuse the
existing credentials and reapply the account's grants. A supplied Secret takes
precedence and the hook never updates it. If creation races with another writer,
the hook rereads the Secret and provisions with the winning credentials.
Chart values under `global.connectorSchedules.database` select the Secret name,
initial username and username/password keys. No schedule password needs to be
supplied for GitOps upgrades. `connectors.databaseName` selects the database
(default `connectors`). With ingestion templates disabled, the hook and reconcile
CronWorkflow are absent.

The hook reads MariaDB admin credentials from `insight-db-creds`. Its dedicated
ServiceAccount can get and patch only the named schedule Secret and create Secrets in the
release namespace. Kubernetes RBAC cannot restrict `create` by resource name;
the Role grants no update, delete or list access. Created Secrets carry
release labels and persist independently of the hook Job. Reconcile's required
`secretKeyRef` entries keep its container waiting in `CreateContainerConfigError`
if its first pass precedes Secret creation. Kubelet retries container startup
once the Secret exists, within the workflow's 1800-second deadline; later cron
passes retry if that deadline expires. Only the dedicated credentials reach reconcile.

The idempotent account hook runs at weight 15, after the connectors service's
migration at 10. Its default role permits exactly SELECT on
`<connectors.databaseName>.connector_schedule_requests_v3`. An external database
administrator must allow the provisioning account to create this account and
role, or provision the equivalent grants before deployment. The runtime account
needs no base-table, write or DDL privileges.

## What's in this directory

```text
deploy/gitops/
├── README.md                    # this file
├── Makefile                     # engineer entry point (bootstrap / system-* / deploy / seal …)
├── Brewfile                     # required tooling (macOS — Linux uses your package manager)
├── .insight-version             # one line: the umbrella chart semver pinned for this repo
├── .gitignore
├── .gitleaks.toml               # pre-commit secret-scanning rules
├── secrets-store.yaml.template  # template for the sample secret store; copy to secrets-store.yaml and fill in
├── bootstrap/
│   ├── argo-rbac.yaml.template  # supplemental Argo RBAC; rendered + applied by Makefile
│   ├── local/                   # per-cluster L0 prereqs (one dir per env)
│   │   ├── envoy-gateway-values.yaml
│   │   ├── gateway.yaml         # shared GatewayClass + Gateway (applied at bootstrap)
│   │   ├── cert-manager-values.yaml
│   │   ├── sealed-secrets-values.yaml
│   │   └── selfsigned-issuer.yaml
│   └── functional-ci/           # L0 prereqs for the ephemeral k3d smoke env
├── system/                      # L2 base values, one dir per service
│   ├── README.md                # services table + secret layout
│   ├── mariadb/                 # values.yaml + SECRETS.md
│   ├── clickhouse/              # values.yaml + SECRETS.md
│   ├── redis/                   # values.yaml + SECRETS.md
│   ├── redpanda/                # values.yaml
│   ├── redpanda-console/        # values.yaml
│   ├── airbyte/                 # values.yaml
│   ├── argo-workflows/          # values.yaml
│   └── victoriametrics/ loki/ tempo/ alloy/ alloy-metrics/
│       kube-state-metrics/ grafana/   # observability stack values
├── environments/
│   ├── local/                   # sandbox env (also the starter template for new envs)
│   │   ├── inventory.yaml.template  # what this cluster has (drives bootstrap / system / seal / deploy)
│   │   ├── values.yaml.template     # umbrella overlay (L3) — wizard cp's to values.yaml on first `make deploy ENV=local`
│   │   ├── keycloak/realms/         # broker realm content (keycloak-config-cli YAML)
│   │   └── sealed-secrets/
│   │       ├── insight-infra/*.yaml.template  # L2 sealed-secret shape (one folder per Kubernetes namespace)
│   │       └── insight/*.yaml.template        # L3 sealed-secret shape
│   ├── functional-ci/           # committed env for the k3d deployment smoke (functional-k3s.yml)
│   └── test-stand/              # the published CI-deployed stand — see its README.md and INFRA.md
└── scripts/
    ├── doctor.sh                # invoked by `make doctor`
    ├── render-diff.sh           # invoked by `make diff`
    ├── render-system-values.sh  # substitutes ${NS_*} into L2 values before helm sees them
    ├── secret-fetch.sh          # password-manager stub for `make seal-secret`
    ├── compose-app-secrets.sh   # derives the app *-config Secrets from insight-db-creds
    ├── airbyte-setup.sh         # post-install Airbyte setup-wizard automation
    ├── provision-ci-deployer.sh # ServiceAccount and RBAC for the test-stand CI deploy
    ├── recreate-test-stand.sh   # tear down + rebuild the test stand
    └── push-deploy-log.sh       # ships the deploy log into in-cluster Loki
```

The wizard at `../compose/insight-init.sh` is shared with the
docker-compose stack. For `ENV=local`, `make deploy ENV=local`
auto-invokes it whenever `environments/local/inventory.yaml` is
missing, then chains `bootstrap → resolve-local-ingress → fetch-cert → seal →
system → keycloak-realm → deploy-app`. For other envs the operator copies
the template manually and runs each target individually.

## Layer model

| Layer | What | Namespace | Driven by |
|-------|------|-----------|-----------|
| L0 | Cluster prereqs (envoy-gateway, cert-manager, sealed-secrets-controller) + the L2/L3 namespaces + the shared `insight` Gateway. | `envoy-gateway-system`, `cert-manager`, `kube-system` | `make bootstrap ENV=<env>` |
| L2 | Shared stateful infra, one Helm release per service. No top-level chain — each cluster picks which services it self-hosts vs. swaps for managed endpoints. | `insight-infra` | `make system-<svc> ENV=<env>` |
| L3 | The Insight umbrella chart, app services only. | `insight` | `make deploy ENV=<env>` |

`NS_APP = insight` and `NS_INFRA = insight-infra` on every cluster.
`ENV` selects the kube-context and the values overlay, **not** the
namespace.

The cluster entry point is the Envoy data-plane Service that Envoy
Gateway creates per Gateway in `envoy-gateway-system`, labeled
`gateway.envoyproxy.io/owning-gateway-name=insight`.

## Prerequisites

Before running any `make` target against a cluster:

1. **Tooling** — `brew bundle install` then `make doctor`. Required:
   `kubectl`, Helm 4, `yq`, `jq`, `kubeseal`, plus whatever your
   password-manager backend needs. The default sample stub only needs
   `yq`.

2. **Reachable cluster** — the target cluster is up. `make` targets
   fail fast with `cannot reach cluster '<ctx>'` if `kubectl
   cluster-info` errors.

3. **Kubeconfig** — `kubectl`, `helm`, and `kubeseal` all read from
   `$KUBECONFIG` (or `~/.kube/config` if unset). If your cluster's
   kubeconfig lives elsewhere, pass it on the make invocation:

   ```bash
   KUBECONFIG=/path/to/config.yaml make deploy ENV=local
   ```

   The wizard prints which kubeconfig it's reading at startup; if the
   context list is empty or wrong, abort and re-invoke with the right
   `KUBECONFIG=` prefix.

4. **Kube-context named `insight-<env>`** — the Makefile expects the
   context for env `<env>` to be called `insight-<env>` (e.g. ENV=local
   → context `insight-local`). If your kubeconfig uses a different
   name, either rename:

   ```bash
   kubectl config rename-context <current-name> insight-<env>
   ```

   or override per `make` call:

   ```bash
   make <target> ENV=<env> KUBE_CTX=<actual-context-name>
   # or once per shell:
   export KUBE_CTX=<actual-context-name>
   ```

## Inventory file

Each env carries an `inventory.yaml` that declares the cluster's topology
in one place: kube-context, namespaces, which L0 controllers to install,
which L2 services to install, which secrets to seal, and whether
`make deploy` requires a `CONFIRM` token. Read by `make bootstrap`,
`make system`, `make seal`, and `make deploy`. The per-service /
per-secret targets (`make system-mariadb`, `make seal-secret …`) remain
available for one-off / rotation work.

Skim `environments/local/inventory.yaml.template` for the schema; it's
the shortest path to understanding what each env can declare. The
wizard generates the concrete `environments/local/inventory.yaml` from
it on the first `make deploy ENV=local`.

## Quick start (local sandbox — kind / k3d / OrbStack)

For `ENV=local`, one command does it all:

```bash
make deploy ENV=local
```

On the first run, when `environments/local/inventory.yaml` is missing,
this auto-invokes the first-run wizard (shared with the docker-compose
stack) which prompts for kube-context, L2 toggles, passwords, and the
tenant ID, then writes:

- `environments/local/inventory.yaml`
- `secrets-store.yaml` (gitignored cleartext) with the entries the
  wizard collected

After the wizard, the same `make deploy ENV=local` continues with the
full chain: `bootstrap → resolve-local-ingress → fetch-cert → seal →
system → keycloak-realm → deploy-app`.
Subsequent `make deploy ENV=local` calls skip the wizard (inventory
already exists) and re-run the chain idempotently.

If you'd rather run the steps manually:

```bash
brew bundle install                  # macOS — Linux uses your package manager
make doctor                          # verify tooling
make bootstrap   ENV=local           # L0
make fetch-cert  ENV=local           # capture the controller's pub cert for `make seal*`

# Stage cleartext Secret manifests in the sample secret store. (Copy
# the template, fill in real passwords. NEVER COMMIT the populated file —
# it's gitignored.)
cp secrets-store.yaml.template secrets-store.yaml
$EDITOR secrets-store.yaml

# Seal everything listed in inventory.secrets. Cleartext is streamed
# via secret-fetch.sh straight into kubeseal — never touches disk.
make seal ENV=local

# L2 — install all shared infra with inventory.system.<svc>: true.
# (Individual `make system-<svc>` targets stay available for one-offs.)
AIRBYTE_SETUP_EMAIL=admin@example.com AIRBYTE_SETUP_ORG=Sandbox \
  make system            ENV=local
make system-status       ENV=local   # what's installed in insight-infra

# L3 — the umbrella app. Applies
# every L3 sealed manifest, waits for `insight-db-creds` to materialise,
# composes the derived `insight-analytics-config`,
# `insight-identity-resolution-config`, and `insight-v3-core-config` Secrets,
# then helm-upgrades. Image tags are
# inherited from the umbrella chart's appVersion — no per-service tag
# overrides are needed in values.yaml for the sandbox path.
make diff   ENV=local                # inspect what would change
make deploy ENV=local
```

`make diff`, `make validate-insight`, and the deploy preview render on the client.
Those renders write local manifests without reading Secrets from the cluster.

## Adding a new environment

The shared wizard only writes the `local` env. For new envs, copy from
the templates:

```bash
# 1. Bootstrap a new env directory from the local templates.
mkdir -p environments/<new>
cp environments/local/inventory.yaml.template environments/<new>/inventory.yaml
cp environments/local/values.yaml.template    environments/<new>/values.yaml

# 2. Edit environments/<new>/inventory.yaml — kube-context, which L0
#    controllers / L2 services / secrets this env wants, whether it's
#    protected.

# 3. Edit environments/<new>/values.yaml — hostname, routes, OIDC,
#    image tags, resource requests, etc. for the new cluster.

# 4. Optionally copy bootstrap/local → bootstrap/<new> and adjust if
#    your cluster needs different envoy-gateway/cert-manager/sealed-secrets
#    values. (The bootstrap/<env>/ dir is read by the bootstrap-*
#    sub-targets; missing = chart defaults.)

# 5. Bootstrap + fetch cert + seal + L2 + L3, individually.
make bootstrap  ENV=<new>
make fetch-cert ENV=<new>
make seal       ENV=<new>
make system     ENV=<new>
make deploy     ENV=<new>           # protected envs need CONFIRM=yes-deploy-<new>
```

Every env runs a real OIDC login — the chart has no auth-off toggle.
The authenticator signs in only through the in-stack Keycloak broker,
and the chart refuses to render unless `keycloak.deploy` and
`keycloakConfig.enabled` are both `true`. To use an upstream identity
provider (Okta, Entra, GitHub, …), register it on the tenant in
`tenants` (next section). The authenticator never signs in against the
upstream provider directly: its tokens carry no `tenant_id`, and the
authenticator refuses them. Seal the authenticator's client secret of the broker realm in an
`insight-oidc` Secret — see
[`environments/local/sealed-secrets/insight/insight-oidc-sealedsecret.yaml.template`](environments/local/sealed-secrets/insight/insight-oidc-sealedsecret.yaml.template).

## Keycloak broker realms as code

Realm content is the top-level `tenants` value of the env values
(ADR-0003, #4459) — a realm change is a pull request, never an admin-UI
session. With `keycloakConfig.enabled: true` and `keycloakConfig.url`
set in the env values, the umbrella's hook Job re-applies the realms on
every deploy (cache off — drift reverts on sync).

Secrets enter only as `$(env:VAR)` placeholders, resolved from the
sealed `insight-keycloak-config` Secret (shape:
[`environments/local/sealed-secrets/insight/insight-keycloak-config-sealedsecret.yaml.template`](environments/local/sealed-secrets/insight/insight-keycloak-config-sealedsecret.yaml.template))
or from other existing Secrets via `keycloakConfig.extraEnv`.

Each tenant has its own Keycloak realm (#4455). Declare the tenants in
the top-level `tenants` value of the env values (#4384). It is required:
realm name, tenant UUID, host, identity providers and first admins. The
chart renders each realm into the `<release>-keycloak-tenant-realms`
ConfigMap, and the hook Job applies only these files.

```yaml
tenants:
  - realm: acme
    tenantId: 0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f
    host: acme.insight.example
    identityProviders:
      - alias: entra
        providerId: oidc
        idpSubClaim: oid
        sourceType: ms-entra          # see "Source type of each provider"
        externalIdClaim: idp_sub
        config:
          # from the discovery document of the provider; Keycloak does not resolve them
          issuer: https://login.microsoftonline.com/<tid>/v2.0
          authorizationUrl: https://login.microsoftonline.com/<tid>/oauth2/v2.0/authorize
          tokenUrl: https://login.microsoftonline.com/<tid>/oauth2/v2.0/token
          jwksUrl: https://login.microsoftonline.com/<tid>/discovery/v2.0/keys
          useJwksUrl: "true"
          validateSignature: "true"
          clientId: $(env:ACME_ENTRA_CLIENT_ID)
          clientSecret: $(env:ACME_ENTRA_CLIENT_SECRET)
          defaultScope: openid email profile
    admins:
      - idp: entra
        externalId: 3f2a1b4c-0000-4000-8000-000000000000   # the oid of the admin: the idpSubClaim above
```

The rendered realm of a tenant:

- pins `tenantId` as the `tenant_id` claim on each identity provider,
  with a `hardcoded-attribute-idp-mapper`, and stamps `idp_sub` from
  `idpSubClaim`. The tenant never comes from upstream claims. A `github`
  provider stamps the field `id` of the GitHub profile by default.
- stamps the alias of the provider as `idp_sub_alias` on each sign-in,
  so a token pairs `idp_sub` with the provider that wrote it.
- serves its issuer on the tenant host: the realm attribute
  `frontendUrl` is `<scheme>://<host>` plus the path of
  `keycloak.hostname`. The scheme is the scheme of `keycloak.hostname`.
  Keycloak 26 uses it for that realm instead of `KC_HOSTNAME`.
- lists all its identity providers on the login page. No flow redirects
  to one default provider.
- keeps its own users. One e-mail in the providers of two tenants gives
  two Keycloak users, and the tenant of each user does not change.
- reads the secret of its `insight-authenticator` client from
  `clientSecretEnv` (default `INSIGHT_AUTHENTICATOR_CLIENT_SECRET`), so
  each tenant host can have its own client secret. The authenticator
  reads the same variable. Add it to `authenticator.extraEnv` with
  `valueFrom.secretKeyRef`, else the render fails. Other tenants use
  `authenticator.oidc.clientSecret`.
- does not link accounts by e-mail. `trustEmail` is `false` unless the
  provider entry sets it. With `true`, one e-mail in two providers of the
  tenant becomes one user, and `idp_sub` changes at each sign-in.

The chart refuses these values and names the replacement in the error:

- `keycloakConfig.tenants`, `keycloakConfig.filesLocations` and
  `keycloakConfig.realmsConfigMap`;
- `authenticator.oidc.brokeredIdps`, `sourceType`, `externalIdClaim`,
  `issuerUrl` and `redirectUri`.

`admins` names the first admins of the tenant. `idp` is the alias of a
provider of the same tenant. `externalId` is the value of the
`idpSubClaim` of that provider for the person, because the login is
looked up by that value. In Entra ID, `sub` and the object ID (`oid`) are
different values. Quote a numeric value, for example a GitHub user ID.
After each install and upgrade, the hook Job
`<release>-identity-resolution-seed-admins` reads the list. For each
admin, it binds the account to a person in the tenant and grants that
person the `admin` role. If the account has a binding in the tenant,
the Job uses that person. The Job never removes a binding or a role.
The Job does not grant `admin` again to a person who held it before.
To restore a revoked admin, grant the role in the UI. To restore a
tenant with no admin, list another account in `admins`. The Job skips
an account excluded as not-a-person and logs an error.
The admin then signs in with no connector data.

`owner: true` on an entry of `admins` also grants the `owner` role. Only
an owner can add, change or remove a connector, and grant or revoke
`owner`. Name one owner or more in each tenant: without an owner, nobody
in the tenant can do these actions. The Job has the same rules for
`owner` as for `admin`: it grants the role one time, and it never
removes the role. Removal of `owner: true` from the values revokes
nothing. To revoke `owner`, an owner sends
`DELETE /v1/person-roles/{id}` to identity-resolution. The Job does not
grant `owner` to a person whose `admin` role was revoked.

The chart refuses
`identityResolution.bootstrapAdminPersonId` and
`authenticator.oidc.resolveBy: email` with `admins`.

### Source type of each provider

With `authenticator.oidc.resolveBy: external_id` (the default), each
identity provider sets `sourceType` and `externalIdClaim`. The
authenticator looks up a login by the source type of its tenant and
provider alias. The realm stamps the alias as the `idp_alias` claim.
With `resolveBy: email`, no provider sets the two fields.

A login without an alias, for example a user of the realm itself, is
refused, unless the tenant has a local login.

### Local login on a test stand

A test stand signs in its personas with a password. Give the tenant a
`localLogin` and list the users in `localLoginUsers`:

```yaml
keycloakConfig:
  allowLocalLogin: true
  extraEnv:
    - name: INSIGHT_SEED_PERSONA_PASSWORD
      valueFrom:
        secretKeyRef: {name: insight-keycloak-config, key: INSIGHT_SEED_PERSONA_PASSWORD}
tenants:
  - realm: insight
    tenantId: 0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f
    host: insight-test.example
    localLogin:
      sourceType: keycloak
      externalIdClaim: idp_sub
      passwordEnv: INSIGHT_SEED_PERSONA_PASSWORD
localLoginUsers:
  insight:
    - id: 9b2c0d4e-0000-4000-8000-000000000001   # the idp_sub of the user
      email: lead@example.com
      firstName: Lead
      lastName: Example
```

- The chart refuses `localLogin` without `keycloakConfig.allowLocalLogin:
  true`. Do not set it on a real install.
- The realm keeps the stock Keycloak password form. It does not redirect
  to a provider, even if it has only one.
- Each user gets the tenant UUID as the `tenant_id` attribute, `id` as
  the `idp_sub` attribute and the password from `passwordEnv`.
- The authenticator looks up a login with no `idp_alias` claim by the
  `sourceType` and `externalIdClaim` of `localLogin`.
- `make keycloak-realm` writes `localLoginUsers` for the seeded roster.

### One host per tenant

The steps to add and suspend a tenant in a hosted install are in
[the tenant runbook](../../docs/operations/MULTI-TENANT-INSTALL.md).

Each tenant signs in on its own host (#4456). With
`tenants`, the chart gives the authenticator one entry in
`idp.hosts` for each tenant:

- the issuer `https://<host><path of keycloak.hostname>/realms/<realm>`;
- the client `insight-authenticator` and the callback
  `https://<host>/auth/callback`;
- the tenant UUID.

The authenticator then applies these rules:

1. The Host of `/auth/login` selects the realm. A host that is not in the
   map gets `403`.
2. The callback must arrive on the host of the sign-in. Else the sign-in
   gets no session.
3. The `tenant_id` of the token must be the tenant of the host. Else the
   sign-in gets no session, and the audit log records
   `login_denied_host_binding` with the reason `tenant_mismatch`.

The chart puts the host map and the CSRF origins in the ConfigMap
`insight-authenticator-hosts`. It renders this ConfigMap in GitOps mode
too, so `compose-app-secrets.sh` does not write these keys. The map holds
no secret. A tenant with its own `clientSecretEnv` gets
`client_secret_env` in its entry. The authenticator reads the client
secret from that variable:

```yaml
authenticator:
  extraEnv:
    - name: ACME_AUTHENTICATOR_CLIENT_SECRET
      valueFrom:
        secretKeyRef: {name: insight-keycloak-config, key: ACME_AUTHENTICATOR_CLIENT_SECRET}
```

The authenticator reads the discovery document of each issuer, so each
tenant host must resolve inside the cluster too.
The chart adds `<scheme>://<host>` of each tenant to the CSRF origins of
the authenticator. The authenticator accepts the
origin of a tenant host only on that host. Tenant hosts share one site, so
`SameSite` does not stop a page of one tenant that posts to another.

Serve all tenant hosts on the routes and on the TLS listener:

```yaml
gateway:
  route:
    hosts: ["*.insight.example"]
keycloak:
  route:
    hosts: ["*.insight.example"]
```

The render fails when a tenant host is not a hostname of
`gateway.route` or `keycloak.route`. A route without hostnames serves all
hosts. The shared Gateway is not part of the chart. Give its `https`
listener a certificate for `*.insight.example`, for example a cert-manager
`Certificate` with that DNS name. A wildcard certificate needs a DNS-01
issuer. Add a DNS record for `*.insight.example` that points to the
Gateway.

### Suspend a tenant

Set `suspended: true` on the tenant in `tenants` and deploy (#4390). The
data stays. The other tenants do not change.

- The realm of the tenant is disabled in Keycloak.
- The authenticator refuses every sign-in of the tenant: `/auth/login`,
  the callback, `/auth/token-login`, personal API tokens and MCP tokens.
  A session or MCP refresh grant of the tenant is revoked when it is
  used. When the authenticator starts, it revokes all of them.
- Connector schedules of the tenant pause. The reconcile loop sets
  `spec.suspend` on its CronWorkflows at its next run. A manual sync
  returns `409` (paused).

The deploy restarts the authenticator and the connectors service by
itself: the host map is in a checksum of the authenticator pods, and the
list of suspended tenants is in the connectors config. A gateway JWT or
an MCP access token that was issued before the restart stays valid until
it expires (5 and 10 minutes by default).

To resume, set `suspended: false` or remove the key, and deploy. The
users sign in again. The schedules run again, unless a schedule has its
own pause.

### Delete the data of a tenant

The tenant delete removes every ClickHouse and MariaDB row of one tenant
(#4390), and the insight-v3-core jobs of the tenant in Redis (#4697): alert
checks, queued alert notifications and the nightly scoring run. Jobs from an
insight-v3-core release before #4646 have no tenant in their ids. The delete
keeps them. It keeps no export. Do not run it on a tenant that you want to
resume: the data does not come back.

The delete refuses to run, and changes nothing, when:

- the tenant is not in `tenants`, or it is not `suspended: true`;
- the install has more than one tenant (the install tenant and each
  `tenants[].tenantId`), and a relation in `presentation` with no
  tenant column holds rows (#4390). The delete cannot separate the
  tenants in it.

To let the delete run, do one of these steps for each relation that the
refusal names, then run the delete again:

- Create the relation again with an `insight_tenant_id` column, and fill
  the column for each row. The delete then removes the rows of the tenant
  from it, as from any tenant relation.
- Drop the relation, but only when no other tenant needs its rows. A drop
  deletes the rows of every tenant.

The delete does not change a relation with no tenant column: the
relations in `presentation` (`class: blocker` in
`src/ingestion/config/tenant-stores.yaml`). In an install with one
tenant, the report lists each one that holds rows under "Kept".

Do these steps:

1. Suspend the tenant (see "Suspend a tenant") and deploy.
2. Set `tenantDelete.tenantId` to the UUID of the tenant and deploy.
   A hook Job counts the rows and deletes nothing.
3. Read the report in the log of the Job pod:
   `kubectl logs job/<release>-tenant-delete`. It lists each relation
   with rows of the tenant, and a total for each database. The lines that
   start with `redis` list each insight-v3-core job of the tenant.
4. Wait until no sync workflow of the tenant runs (`kubectl get workflows`).
   A sync that runs can write rows during the delete.
5. Set `tenantDelete.apply: true` and deploy. The Job deletes the rows
   and the jobs, and prints the same report with the deleted counts.
6. Remove the connectors of the tenant. Keep the tenant suspended until
   this step is done. The suspend is the only thing that stops the
   schedules of the tenant: reconcile finds the tenants from the labels
   of the connector Secrets, not from `tenants`.
   - Delete the connector Secrets of the tenant:
     `kubectl -n <namespace>-connector-secrets delete secret -l insight.cyberfabric.com/tenant=<tenant>`.
   - Delete the sync CronWorkflows of the tenant:
     `kubectl -n <namespace> delete cronworkflow -l insight.cyberfabric.com/tenant=<tenant>`.
   - In Airbyte, delete each source whose name ends with `-<tenant>`.
     Airbyte deletes its connections.
   - Run the two commands again with `get` instead of `delete`. Make sure
     that they find nothing.
7. Remove `tenantDelete` and the tenant from `tenants`, and deploy.

What the delete does, for each relation in the catalogue:

- `tenant` and `builtin`: delete the rows of the tenant. A `builtin` row
  with no tenant stays.
- `child`: delete the rows whose parent row is a row of the tenant.
- `transient` (`dbt_test__audit`): drop the table. The next data quality
  run makes it again.
- The insight-v3-core dataset tables of the tenant (`remove` in the
  report): delete the rows of the tenant, then drop the table. The
  `datasets` registry row of the tenant names each table. The Job fails,
  and keeps the table, when rows of another tenant stay in it.
- `install` and `external`: no change. The Keycloak realm, the Airbyte
  objects, the CronWorkflows and the Redis keys of the tenant other than
  the insight-v3-core jobs stay.

The reconcile loop writes no history rows for a suspended tenant. After the
delete, the Job counts the rows of the tenant in each table again. This
includes the tables that were empty at the first count. The Job deletes
the rows that arrived late. It fails when rows of the tenant stay.

All MariaDB deletes are one transaction. ClickHouse deletes are mutations
that wait for every replica. If the Job fails, examine the log and deploy
again: a second run deletes only the rows that are left. A run with no
rows to delete reports 0.

A refused or failed Job fails the upgrade hook. Read the reason in the
log of the Job pod.

### Move a one-realm install to tenants

Do these steps in one change. If you skip one, the upgrade hook fails or
the users lose their accounts.

1. Add the tenant to `tenants` with `realm: insight-broker`.
   The realm name keeps the Keycloak users, the issuer and the redirect
   URI that the upstream provider has registered.
2. Set `host` to the host of the install. The upstream redirect URI
   `https://<host>/kc/realms/insight-broker/broker/<alias>/endpoint`
   then does not change.
3. Keep the alias of each provider.
4. Remove `keycloakConfig.filesLocations`, `keycloakConfig.realmsConfigMap`
   and the env realm file. The chart refuses both keys. The Job does not
   set `INSIGHT_TENANT_ID`, so a realm file that names it fails the import.
5. Put each provider secret in `insight-keycloak-config` under the name
   that its `$(env:...)` placeholder in `config` uses.
6. Keep `host` a hostname of `gateway.route` and `keycloak.route`. The
   authenticator selects the realm by host. Remove
   `authenticator.oidc.issuerUrl` and `redirectUri`: the chart refuses them.
7. Move `authenticator.oidc.sourceType` and `externalIdClaim` to each
   provider of the tenant. The chart refuses the install-wide keys.
8. Copy `trustEmail` of each provider from the old realm. Only a provider
   with `trustEmail: true` links a first sign-in to an account with the
   same e-mail.

The rendered realm has no password form. It binds its own flows. The
import deletes the flows of the old realm that nothing references:

- `insight-tenant-browser`: the Keycloak session, then the identity
  provider. A tenant with one provider redirects to it. A tenant with more
  providers shows their buttons on `login.ftl` of the `insight` theme.
- `insight-tenant-first-broker-login`: creates the user at the first
  sign-in, with no profile review.
- `insight-tenant-first-broker-login-link`: the same, and links an account
  with the same e-mail. Providers with `trustEmail: true` use it.

A first sign-in through a provider without `trustEmail` fails when a user
with the same e-mail exists. Keycloak shows an error page and links
nothing. Set `trustEmail: true` only for a provider that verifies e-mails.

The realm also sets these values:

- `sslRequired: external`.
- `registrationEmailAsUsername: true`. A new user gets the e-mail as its
  username, so `idp-auto-link` links by e-mail only.
- A user profile in which only the e-mail is required. Only an admin can
  change the e-mail.
- `VERIFY_PROFILE` and `UPDATE_PASSWORD` are off.
- `bruteForceProtected: false`. No user has a password, and posts of wrong
  passwords would lock out users who sign in with a provider. A moved
  realm keeps the value of its old realm file unless the import sets it.
- The client allows the `offline_access` scope. An offline session ends
  after 8 h, the session lifetime of the authenticator.

The Job imports tenant realms with `IMPORT_MANAGED_COMPONENT=no-delete`.
Without remote state, the import keeps the realm keys.

Do not bind a realm without the `insight` theme. The stock `login.ftl`
shows a password form.

CI runs `deploy/compose/keycloak/tests/tenant_contract_guard.py`. The
guard does these checks:

1. It checks every committed realm file and the realms the chart renders
   from `deploy/compose/keycloak/tests/two-tenants.values.yaml`. Each
   realm declares one UUID tenant in `attributes.insightTenantId`. Each
   identity provider pins that tenant. No mapper takes the tenant from
   upstream claims. The browser flow has no password form, and each
   provider is reachable.
2. It confirms that the check refuses broken realms, for example an
   identity provider that pins another tenant, or a redirect to one of
   several providers.
3. It imports the two tenant realms into a throwaway Keycloak with the
   `insight` theme and one upstream provider. Tenant A must redirect to
   its provider. The login page of tenant B must show each provider and
   no form.
4. It signs in one e-mail with no name to tenant A, tenant B and tenant A
   again. It asserts one user per realm with its own tenant, and no
   profile form.
5. It signs in through a provider with `trustEmail: true` and asserts the
   link to the user with the same e-mail. A sign-in through a provider
   without it must fail and link nothing.
6. It signs in with the `offline_access` scope and asserts an offline
   token that expires within the offline session lifespan.

## Secret management

Sealed secrets ([Bitnami sealed-secrets](https://github.com/bitnami-labs/sealed-secrets))
keep the encrypted Kubernetes Secret manifest in git. The
controller installed by `make bootstrap` decrypts at apply time. Only
the matching cluster's controller can decrypt a given sealed manifest;
the cleartext lives in your password manager.

`make seal-secret` calls `scripts/secret-fetch.sh <resource-name>`
under the hood. The shipped stub reads from a local
`secrets-store.yaml` file (see `secrets-store.yaml.template` for the
format). **Replace this stub before you go to production.** Plug in
whichever password manager / vault / KMS you use:

| Backend | Sketch of the script |
|---------|----------------------|
| HashiCorp Vault | `vault kv get -format=json secret/insight/$1 \| jq -r '.data.data.manifest'` |
| 1Password CLI | `op item get "$1" --vault Insight --format json \| jq -r '.fields[] \| select(.label=="manifest").value'` |
| AWS Secrets Manager | `aws secretsmanager get-secret-value --secret-id "$1" --query SecretString --output text` |
| Bitwarden CLI | `bw get notes "$1"` |
| GPG-encrypted files | `gpg --decrypt "secrets/$1.gpg"` |

The contract is just: argument 1 is a resource name, stdout is a
Kubernetes Secret manifest (YAML or JSON; kubeseal accepts both).
Exit non-zero on lookup failure.

Per-service key shapes are in [`system/<svc>/SECRETS.md`](system/).

### AI assist keys

The analytics AI assist is off by default. To turn it on, do these steps:

1. Seal an `insight-ai-assist` Secret with the key `token-encryption-key`.
   If the install already has an encryption key, use that key.
   Generate a new key (`openssl rand -base64 32`) only when you turn AI assist on for the first time.
2. Add the key `api-key` to the same Secret. This is one Anthropic key for the stand.
   Explain can use personal keys without it. The v3 chat uses only this key: without it, the chat answers 500.
3. Add `{ name: insight-ai-assist, enabled: true }` to `secrets.services` in the inventory.
4. In `environments/<env>/values.yaml`, set `analytics.aiAssist.enabled: true`
   and `analytics.aiAssist.credentialsSecret: insight-ai-assist`.
   Set `adminOnly` and `model` there too, if the defaults do not apply.

`scripts/compose-app-secrets.sh` writes `enabled`, `admin_only` and `model`
into `insight-analytics-config`, with the same defaults as the chart. The
analytics pod reads the two keys from `insight-ai-assist` by `secretKeyRef`.
The script stops with an error when the Secret is missing, or when its
`token-encryption-key` is not base64 of 32 bytes. A change to `enabled`,
`adminOnly`, `model` or `credentialsSecret` restarts the analytics pods.

To turn AI assist on for one tenant only, keep `analytics.aiAssist.enabled: false`
and set `tenants[].settings.aiAssist.enabled: true` on that tenant. Do steps 1–3 and
set `credentialsSecret` as above. A tenant can also set `aiAssist.adminOnly` and
`metricCatalog.tenantMetricsEnabled`. See `tenants` in the chart `values.yaml`.

Do not replace a `token-encryption-key` that is in use. Analytics then
cannot read the API keys that people stored, and each person must paste
theirs again. Do not put `tokenEncryptionKey` or
`apiKey` in `values.yaml`. The script stops with an error when it finds them there.

### Sealed-secret templates in this directory

The committed `*.yaml.template` files under
`environments/local/sealed-secrets/` show the **shape** of a sealed
manifest — they intentionally don't contain working ciphertext, because
a SealedSecret can only be decrypted by the cluster it was sealed
against. Run the `make seal-secret …` commands (or `make deploy
ENV=local`, which seals everything in the inventory) and you'll get
real `*.yaml` siblings beside them, safe to commit.

## Chart-pin flow (L3)

1. The public Insight repo's CI publishes umbrella chart versions to
   `oci://ghcr.io/constructorfabric/charts/insight:<semver>` per merge to
   `main`.
2. The `.insight-version` file in this repo pins one semver. Bump it
   to promote a new chart version. The Makefile reads it as
   `INSIGHT_VERSION` and passes `--version $INSIGHT_VERSION` to every
   `helm` invocation.
3. `make deploy` pulls the chart at the pinned version and runs `helm upgrade --install`.
   Helm uses `--rollback-on-failure` unless `deploy.atomic` is `false`.
   Set `deploy.wait` to select a Helm wait strategy. The default is `watcher`.

### Automating the `.insight-version` bump

In this repo the bump is automated: the `publish-chart` job in
`.github/workflows/build-images.yml` writes the newly published semver
into `deploy/gitops/.insight-version` and commits it at the end of each
publish. (Consequence: a checkout of the SHA that triggered the publish
still holds the PREVIOUS release in that file — resolve "latest" from
the OCI registry, not from the file, when reacting to a publish event.)

A standalone deployment repo has to wire its own bump; the pattern is:

1. List semver tags at the chart registry on a cron schedule (e.g.
   hourly):
   ```bash
   skopeo list-tags docker://ghcr.io/constructorfabric/charts/insight \
     | jq -r '.Tags[]' | grep -E '^[0-9]+\.[0-9]+\.[0-9]+$' | sort -V | tail -1
   ```
2. If the highest tag is newer than `.insight-version`, write it and
   commit. Restrict which envs auto-bump (typically `dev` only;
   production envs go through a reviewed PR).
3. Pin a hotfix by excluding the env from the auto-bump list until the
   hotfix is in flight.

Wire this into GitHub Actions, GitLab CI, Gitea Actions, Jenkins,
Argo CD ApplicationSet, etc. — the chart artifact is reachable from
any of them.

### Bumping per-service image tags

Some envs pin specific image tags below the chart's appVersion (e.g.
to roll out a hotfix on one service ahead of a new chart). These live
under `<service>.image.tag` in `environments/<env>/values.yaml`. Same
automation pattern — list tags from GHCR, write the file, commit.

## TLS certificates

`make bootstrap` installs cert-manager + a `selfsigned-cluster-issuer`
and `local-ca` ClusterIssuer. Those are fine for fully internal envs
and the local sandbox; **any env with a public hostname (real OIDC,
browser access) needs a real cert** because browsers and OIDC
providers don't trust self-signed CAs.

Apply a Let's Encrypt issuer separately (it's a per-env decision —
which solver, which email, prod vs staging). HTTP-01 needs port 80
reachable from the public internet; DNS-01 works through Cloudflare,
Route 53, etc.

TLS terminates at the shared Gateway. In `bootstrap/<env>/gateway.yaml`,
annotate the `insight` Gateway and add an https listener that references
the cert Secret:

```yaml
metadata:
  annotations:
    cert-manager.io/cluster-issuer: letsencrypt-prod   # or letsencrypt-staging
spec:
  listeners:
    - name: https
      protocol: HTTPS
      port: 443
      hostname: <fqdn>
      tls:
        mode: Terminate
        certificateRefs:
          - name: insight-<env>-tls
      allowedRoutes:
        namespaces:
          from: Selector
          selector:
            matchExpressions:
              - key: kubernetes.io/metadata.name
                operator: In
                # Substituted from inventory.yaml `namespaces.*` at apply time.
                values: [${NS_APP}, ${NS_INFRA}]
```

cert-manager (installed with `config.enableGatewayAPI=true`) watches
`Gateway` objects, sees the annotation, and creates a `Certificate`
resource which solves the ACME challenge and writes the cert into the
referenced Secret.

## Pre-commit hook (recommended)

```bash
brew install gitleaks pre-commit
cat > .pre-commit-config.yaml <<'EOF'
repos:
  - repo: https://github.com/gitleaks/gitleaks
    rev: v8.18.4
    hooks:
      - id: gitleaks
        args: ['--config', '.gitleaks.toml']
EOF
pre-commit install
```

Catches the accidental commit of a cleartext password / `*-plain.yaml`
/ unsealed Kubernetes Secret. Sealed manifests are allowlisted (their
`encryptedData` blocks aren't secrets in the meaningful sense).
