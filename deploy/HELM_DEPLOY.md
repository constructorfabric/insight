# Deploying Insight with Helm (single umbrella chart)

This runbook shows a platform or DevOps engineer how to install the Insight business app on an existing Kubernetes cluster using only `helm` and `kubectl` — no GitOps controller, no CI pipeline. You edit a small set of values, secret, and connector files, then apply them directly with tools already on your workstation. This is the opposite of GitOps: instead of a reconciler (like Argo CD) continuously syncing this repo's manifests, you run each command once, in order, and re-run `helm upgrade` whenever something changes.

## Contents

<!-- toc -->

- [Contents](#contents)
- [Overview](#overview)
- [Prerequisites](#prerequisites)
  - [Cluster and CLI tools](#cluster-and-cli-tools)
  - [Cluster-level dependencies](#cluster-level-dependencies)
  - [Running external infrastructure](#running-external-infrastructure)
- [Step 0 — Collect the values Step 1 needs](#step-0--collect-the-values-step-1-needs)
  - [Generate the tenant ID](#generate-the-tenant-id)
  - [Look up the external service addresses](#look-up-the-external-service-addresses)
  - [Find the Airbyte namespace](#find-the-airbyte-namespace)
  - [Compose the Redpanda brokers string](#compose-the-redpanda-brokers-string)
  - [Prepare the Keycloak database](#prepare-the-keycloak-database)
  - [Register the broker with your identity provider](#register-the-broker-with-your-identity-provider)
  - [Read the Argo workflow-controller instance ID](#read-the-argo-workflow-controller-instance-id)
- [Step 1 — Configure values/umbrella.yaml](#step-1--configure-valuesumbrellayaml)
- [Step 2 — Fill the secret files](#step-2--fill-the-secret-files)
  - [secrets/insight-db-creds.yaml](#secretsinsight-db-credsyaml)
  - [secrets/insight-authenticator-signing-keys.yaml](#secretsinsight-authenticator-signing-keysyaml)
  - [secrets/insight-keycloak-admin.yaml](#secretsinsight-keycloak-adminyaml)
  - [secrets/insight-keycloak-config.yaml](#secretsinsight-keycloak-configyaml)
  - [The tenant realm](#the-tenant-realm)
- [Step 3 — Create the namespaces and apply the secrets](#step-3--create-the-namespaces-and-apply-the-secrets)
- [Step 4 — Install with Helm](#step-4--install-with-helm)
- [Step 5 — Verify the install](#step-5--verify-the-install)
  - [Where the logs go](#where-the-logs-go)
- [Step 6 — Configure connectors (optional)](#step-6--configure-connectors-optional)
- [Step 7 — Seed demo data (test stands only)](#step-7--seed-demo-data-test-stands-only)
- [Appendix — Reference](#appendix--reference)
  - [values/umbrella.yaml placeholders](#valuesumbrellayaml-placeholders)
  - [Where insight-v3-core runs](#where-insight-v3-core-runs)
  - [secrets/insight-db-creds.yaml keys](#secretsinsight-db-credsyaml-keys)
  - [secrets/insight-authenticator-signing-keys.yaml keys](#secretsinsight-authenticator-signing-keysyaml-keys)
  - [secrets/insight-keycloak-config.yaml keys](#secretsinsight-keycloak-configyaml-keys)

<!-- /toc -->

## Overview

Insight reads engineering and collaboration data from your tools (Jira, Slack, GitHub, and so on), pipelines it through ClickHouse, and serves metrics to a dashboard behind an OIDC (OpenID Connect, the login protocol) login. It installs as five first-party services in one Helm "umbrella" chart — bundled sub-charts, so a single `helm install` deploys everything — published at `oci://ghcr.io/constructorfabric/charts/insight`. The five are:

- **Gateway** (`insight-gateway`, alias `gateway`) — the OpenResty edge. It owns the chart's only public route (a Gateway API `HTTPRoute`) and is the single entrance to the cluster: it routes `/*` to the Frontend and `/api/*` to Analytics/Identity, performing a cached cookie-to-JWT exchange against the Authenticator's `/internal/authz` endpoint (a per-pod Lua cosocket lookup, not nginx's `auth_request`) and injecting the resulting gateway JWT into upstream requests.
- **Authenticator** (`insight-authenticator`, alias `authenticator`) — a separate pod that performs the OIDC login with the Keycloak broker, keeps Redis-backed sessions, and mints the ES256 gateway JWT the Gateway injects downstream.
- **Analytics** (`insight-analytics`, alias `analytics`) — serves metrics from the ClickHouse Gold layer.
- **Identity Resolution** (`insight-identity-resolution`, alias `identityResolution`) — resolves people and org data from MariaDB. `identityResolution.deploy: true` is the chart default and effectively required: the Authenticator's login-bootstrap person lookup only exists on this service (constructorfabric/insight#1960), so the chart's `insight.validate` render-time check refuses to install with it off.
- **Frontend** (`insight-frontend`, alias `frontend`) — the web UI (dashboard); optional (`frontend.deploy`, default `true`).

The chart also bundles **Keycloak** (`keycloak`), the identity broker. It is the only sign-in path. The authenticator signs in only through Keycloak, and Keycloak federates your identity provider (Entra ID, Okta, GitHub, and so on). The `keycloakConfig` hook Job applies one Keycloak realm for each tenant in `tenants`. The chart renders each realm from your values. Each identity provider of a realm pins the tenant of that realm as the `tenant_id` claim. The chart refuses to render unless `keycloak.deploy` and `keycloakConfig.enabled` are both `true`.

This guide installs Insight with one tenant. To serve more than one tenant from one install, install with this guide first, then read [the tenant runbook](../docs/operations/MULTI-TENANT-INSTALL.md).

You supply one values file, secret files, and optionally one Secret per connector (see [deploy/CONNECTORS.md](./CONNECTORS.md)) — no GitOps repo, CI or auto-reconciliation. The data infrastructure is your side of the contract; see [Prerequisites](#running-external-infrastructure).

## Prerequisites

### Cluster and CLI tools

- A Kubernetes cluster you can already reach with `kubectl`, with permission to create namespaces, Secrets, workloads, and Roles/RoleBindings — including in Airbyte's namespace when it differs from the app's, where the chart installs a Role letting its jobs read Airbyte's auth Secret. That namespace must exist before you install. The chart creates `<namespace>-connector-secrets` itself (Step 3).
- Helm 4 to pull and install the OCI chart.
- `kubectl`, plus `openssl`, `uuidgen` (or `python3`) and `base64` for the commands in Steps 0–3.

### Cluster-level dependencies

Install all three of these before the chart — it bundles none of them:

- **A Gateway API implementation, with a `Gateway` for the chart to attach to.** Envoy Gateway is what this repo installs and tests against; any conformant implementation works. Create (or pick) a `Gateway` and point `gateway.route.parentRef.name` / `gateway.route.parentRef.namespace` at it — the chart publishes a single `HTTPRoute` that attaches there: UI at `/`, APIs under `/api/`.

  > **Breaking change for chart consumers:** earlier chart releases published a Kubernetes `Ingress` and read `gateway.ingress.*` (className, host, tls). Those values are gone — the chart now renders an `HTTPRoute` and reads `gateway.route.*`, and an ingress controller alone is no longer enough. Before upgrading, install a Gateway API implementation, create a `Gateway`, and move your host and TLS configuration as described below.
- **An upstream identity provider that Keycloak can federate** — Entra ID, Okta, GitHub, or another OIDC or OAuth provider. Do not point the authenticator at this provider. The bundled Keycloak broker is the only supported sign-in path, and there is no auth-off switch. Keycloak also needs a MariaDB database; Step 0 creates it.
- **cert-manager, plus a `ClusterIssuer` of your own.** The authenticator's TLS-discovery sidecar (`authenticator.tlsDiscovery.enabled`, default `true`) creates a `cert-manager.io/v1` `Certificate`, and Analytics verifies the authenticator's JWKS against that CA — load-bearing, not optional. Point `authenticator.tlsDiscovery.issuerRef.name` at an issuer your cluster actually has: the chart's `local-ca` default exists only in this repo's local k3s sandbox (`deploy/gitops/bootstrap/local/selfsigned-issuer.yaml`). Any issuer works, self-signed included — the certificate is internal-only and unrelated to the TLS certificate on your Gateway's HTTPS listener. (Identity Resolution verifies the same way as Analytics.)

Confirm the cluster-side pieces:

```sh
kubectl get crd httproutes.gateway.networking.k8s.io          # Gateway API CRDs installed
kubectl get gateway -A                          # the Gateway for gateway.route.parentRef
kubectl get crd certificates.cert-manager.io    # cert-manager CRDs installed
kubectl get clusterissuer                       # pick one for tlsDiscovery.issuerRef.name
```

### Running external infrastructure

All six systems below must already run and be reachable from the cluster. The chart installs none of them: ClickHouse, MariaDB, Redis and Redpanda are wired in by host/credentials, Airbyte and Argo via `airbyte.namespace` and `ingestion.reconcile.argoInstanceId` — Step 0 reads those off your cluster.

Argo is the exception to "only wired in": the chart installs WorkflowTemplates and CronWorkflows into `insight`, so its CRDs must be present, at >= 3.5 for the plural `schedules:` field. Without Argo, set `ingestion.templates.enabled: false` or the install fails with `no matches for kind "WorkflowTemplate"`.

| System | Used for |
|--------|----------|
| ClickHouse | The Bronze (raw), Silver (conformed) and Gold (query-ready) layers; Analytics serves metrics from Gold |
| MariaDB | The `identity` database Identity Resolution resolves people and org data from |
| Redis | The authenticator's session store, and insight-v3-core's alerts and nightly scoring |
| Redpanda | Kafka-compatible event stream |
| Airbyte | Runs the connectors (Jira, Slack, GitHub, …) that load Bronze |
| Argo Workflows | Runs the dbt transforms Bronze → Silver → Gold, and the Airbyte sync workflows |

Two things on those systems are yours to create:

- **MariaDB: the `insight` database and login.** The pre-install hook creates only Identity Resolution's `identity`, and Analytics' pre-install `migrate` hook Job needs this one — without it `--wait` burns its whole timeout and fails.

  ```sql
  CREATE DATABASE IF NOT EXISTS `insight`
    CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;
  CREATE USER IF NOT EXISTS `insight`@`%` IDENTIFIED BY '<mariadb-password>';
  GRANT ALL ON `insight`.* TO `insight`@`%`;
  ```

- **ClickHouse: the `clickhouse.username` account, holding CREATE DATABASE.** The pre-install hook creates the ten databases the release owns as that user (`clickhouse.database`, `staging`, `silver`, `identity`, `config`, `presentation`, `product_usage`, `ingestion_history`, `insight_datasets`, `dbt_test__audit`); `bronze_*` is created by `destination-clickhouse` at sync time. In cluster mode (`clickhouse.clusterMode`) the same user also needs `REMOTE ON *.*`. The chart has no separate admin account. Only the hooks use this account. The same hook creates one user for each service with `access_management`, and each service logs in as its own user (see the key table below). The server must run ClickHouse 24.10 or later, because the roles grant SELECT on `bronze_*` with a wildcard grant.

Run every command below from the directory holding your `values/` and `secrets/` files; Steps 1 and 2 give you their full contents.

## Step 0 — Collect the values Step 1 needs

Generate the tenant ID, then read the rest off the cluster. Each dependency may sit in its own namespace, or outside the cluster entirely.

### Generate the tenant ID

A lowercase UUID, set once in `authenticator.oidc.defaultTenantId` and never changed after the first sync — it is the only place the chart reads the install tenant from, and it refuses to render with any of the keys that used to copy it (`global.tenantDefaultId`, `ingestion.reconcile.tenantId`, `identityResolution.seed.tenantDefaultId`). (Local/dev against the compose wizard or the seed generators reuses their fixed `00000000-df51-5b42-9538-d2b56b7ee953`.) Write the same UUID as the `tenantId` of the tenant in `tenants`. Each identity provider of the tenant realm stamps it as the `tenant_id` claim. The tenant never comes from the upstream provider. The authenticator refuses a token that has no `tenant_id` claim, or a claim that is not a UUID.

```sh
uuidgen | tr '[:upper:]' '[:lower:]'    # no uuidgen? python3 -c 'import uuid; print(uuid.uuid4())'
```

### Look up the external service addresses

Every host is `<svc>.<its-own-namespace>.svc.cluster.local`, or any resolvable host or IP off-cluster. The ClickHouse, MariaDB and Redis ports are already in the skeleton, so you supply only the host.

```sh
kubectl get svc -A | grep -Ei 'clickhouse|mariadb|redis|redpanda|airbyte'
```

### Find the Airbyte namespace

Set `airbyte.namespace` to the namespace the Airbyte release runs in. It drives both the computed API URL and the namespace the jobs read `airbyte-auth-secrets` from, so `airbyte.apiUrl` stays empty unless your Airbyte sits behind a non-standard URL.

```sh
kubectl get svc -A | grep airbyte-server
  # the namespace in that row is airbyte.namespace
  # computed URL: http://<releaseName>-airbyte-server-svc.<that-namespace>.svc.cluster.local:8001
```

### Compose the Redpanda brokers string

`redpanda.brokers` takes one comma-separated `host:port` bootstrap string, not the host/port pair the other datastores take, aimed at the internal Kafka API listener. Read the port rather than assuming `9093` — that is the `redpanda/redpanda` chart's default, while this repo's compose stack uses `9092`.

```sh
kubectl -n <redpanda-ns> get svc <redpanda-svc> -o jsonpath='{range .spec.ports[*]}{.name}={.port}{"\n"}{end}'
  # compose <redpanda-svc>.<redpanda-ns>.svc.cluster.local:<kafka port>
  # e.g. redpanda.insight-infra.svc.cluster.local:9093
```

### Prepare the Keycloak database

Keycloak stores its realm and users in MariaDB. Create its database and login on the MariaDB server from Prerequisites:

```sql
CREATE DATABASE IF NOT EXISTS `keycloak`
  CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;
CREATE USER IF NOT EXISTS `keycloak`@`%` IDENTIFIED BY '<keycloak-db-password>';
GRANT ALL ON `keycloak`.* TO `keycloak`@`%`;
```

Put the password in the Secret that `keycloak.database.passwordSecret` names. Step 2 adds it to `insight-db-creds` as `keycloak-db-password`.

### Register the broker with your identity provider

Keycloak serves under `https://<HOST>/kc` on the same Gateway as the UI. The tenant has its own realm. Choose a realm name `<REALM>`, for example `acme`: lowercase letters, digits and dashes. The authenticator's issuer is `https://<HOST>/kc/realms/<REALM>`.

1. Choose an alias for the provider, for example `entra` or `github`. The alias is part of the redirect URI and of `tenants`.
2. In the upstream provider, register a **confidential** client with the redirect URI `https://<HOST>/kc/realms/<REALM>/broker/<IDP_ALIAS>/endpoint`.
3. Record its client ID and client secret. For an OIDC provider, also record these values from its discovery document (`<issuer>/.well-known/openid-configuration`): `issuer`, `authorization_endpoint`, `token_endpoint` and `jwks_uri`. Keycloak does not read the discovery document of a provider that you import as config.
4. Generate the secret of the authenticator's client in the tenant realm: `openssl rand -hex 32`. Step 1 and Step 2 both use this value.

The authenticator pod must reach `https://<HOST>/kc` from inside the cluster. The browser must reach the same URL. Otherwise the `iss` claim does not match, and every login fails.

### Read the Argo workflow-controller instance ID

Set `ingestion.reconcile.argoInstanceId` to the controller's configured `instanceID` only when it is pinned to one; no match means leave it empty — the common case, where the reconcile workflows go unlabelled and any controller accepts them.

```sh
kubectl -n <argo-ns> get cm | grep workflow-controller     # name varies by chart version
kubectl -n <argo-ns> get cm <cm> -o jsonpath='{.data.config}' | grep -i instanceID   # newer charts nest it under `config:`
kubectl -n <argo-ns> get cm <cm> -o jsonpath='{.data.instanceID}{"\n"}'              # older ones use a top-level key
```

## Step 1 — Configure values/umbrella.yaml

Create `values/umbrella.yaml` from the skeleton below and replace every `<...>` placeholder. No passwords here — they go in the Step 2 secret files.

```yaml
## values/umbrella.yaml — the only values file you need.
## Fill every <...> placeholder. Passwords are NEVER here — see the secret files.
credentials:
  deploymentMode: helm               # helm | gitops (gitops forbids autoGenerate:true)
  autoGenerate: true                 # BYO compose; won't overwrite a labelless insight-db-creds

global:
  # imagePullSecrets: []             # [{name: my-regcred}] for a private registry

# Datastore wiring — every dep is external; the chart only dials it.
clickhouse:
  host: <CLICKHOUSE_HOST>            # e.g. clickhouse.<its-ns>.svc.cluster.local
  port: 8123               # reachable from the insight namespace
  database: insight
  username: insight
mariadb:
  host: <MARIADB_HOST>
  port: 3306
  database: insight
  username: insight
redis:
  host: <REDIS_HOST>
  port: 6379
redpanda:
  brokers: "<REDPANDA_BROKERS>"      # e.g. redpanda.<its-ns>.svc.cluster.local:9093

# Ingestion — point at existing Airbyte + Argo; install the dbt WorkflowTemplates.
ingestion:
  templates:
    enabled: true
  reconcile:
    destinationName: clickhouse-bronze
    argoInstanceId: "<ARGO_INSTANCE_ID>"     # match the controller's instanceID (Step 0); leave "" if unpinned
airbyte:
  namespace: "<AIRBYTE_NAMESPACE>"   # where the Airbyte release runs; "" = the app namespace
  apiUrl: ""                         # "" = computed from releaseName + namespace; set only for a non-standard URL

analytics:
  replicaCount: 1                    # chart default 2; bump for HA
  resources:
    requests: { cpu: 100m, memory: 128Mi }
    limits:   { cpu: 500m, memory: 512Mi }

gateway:
  replicaCount: 1
  route:                             # the only HTTPRoute the chart publishes; the gateway
    enabled: true                    # itself routes / to the UI and /api/* to Analytics
    parentRef:                       # and Identity, from subchart defaults you need not set
      name: <GATEWAY_NAME>           # the Gateway API `Gateway` the route attaches to
      namespace: <GATEWAY_NAMESPACE>
    host: <HOST>
  resources:
    requests: { cpu: 100m, memory: 128Mi }
    limits:   { cpu: 500m, memory: 256Mi }

authenticator:
  replicaCount: 1
  # ES256 signing keys — see Step 2. MUST already exist as a Secret before install.
  signingKeysSecret: "insight-authenticator-signing-keys"
  # cert-manager Certificate for the JWKS-discovery sidecar (internal TLS only).
  tlsDiscovery:
    enabled: true
    issuerRef:
      name: <CLUSTER_ISSUER>          # your cluster's ClusterIssuer; the chart's `local-ca`
                                      # default only exists in the local k3s sandbox
      kind: ClusterIssuer             # or Issuer, if yours is namespaced into `insight`
  oidc:
    clientId: "insight-authenticator"                       # the client the tenant realm defines
    clientSecret: "<AUTHENTICATOR_CLIENT_SECRET>"           # the value from Step 0; Step 2 gives Keycloak the same value
    defaultTenantId: "<TENANT_ID>"    # MUST be set — the UUID from Step 0; the broker stamps it on every token
    scopes: ["openid"]                # the tenant realm adds email, tenant_id and idp_sub itself
    # provisionOnLogin: true         # let a roster member enter on first login instead of waiting
                                      # for the nightly persons-seed — which links by e-mail, so a
                                      # member whose directory publishes none never gets a person.
                                      # Note the indentation: this is authenticator.oidc.*, and a
                                      # misplaced key is ignored in silence. See "First login
                                      # provisioning" below before turning it on.
  # csrfOrigins: ["https://<HOST>"]  # fail-closed by default: if the UI's POST /auth/logout,
                                     # /auth/refresh or DELETE /auth/sessions return 403, set this

keycloak:                            # the identity broker; required
  deploy: true
  hostname: "https://<HOST>/kc"      # MUST end in /kc — the URL the browser AND the authenticator reach
  admin:
    existingSecret: insight-keycloak-admin   # Step 2
  database:
    host: <MARIADB_HOST>
    port: 3306
    name: keycloak
    username: keycloak
    passwordSecret: { name: insight-db-creds, key: keycloak-db-password }
  route:                             # exposes only /kc/realms and /kc/resources on the Gateway
    enabled: true
    host: <HOST>
    parentRef:
      name: <GATEWAY_NAME>
      namespace: <GATEWAY_NAMESPACE>

keycloakConfig:                      # applies the tenant realms on every install and upgrade; required
  enabled: true
  url: "http://insight-keycloak:8085/kc"   # in-cluster Service of the bundled Keycloak
  allowInsecureUrl: true             # plain HTTP is accepted only on the cluster network
  existingSecret: insight-keycloak-config  # Step 2

tenants:                             # REQUIRED: one Keycloak realm for each tenant (top level, not under keycloakConfig)
  - realm: "<REALM>"
    tenantId: "<TENANT_ID>"        # the same UUID as authenticator.oidc.defaultTenantId
    host: "<HOST>"                 # Keycloak serves the realm at https://<HOST>/kc
    identityProviders:             # the login page lists every provider here
      - alias: "<IDP_ALIAS>"
        displayName: "<IDP_DISPLAY_NAME>"
        providerId: oidc           # the Keycloak provider type: oidc, keycloak-oidc or github
        idpSubClaim: "<IDP_SUB_CLAIM>"   # the upstream stable user id, e.g. oid for Entra.
                                   # Default: sub; for github, the profile field id
        sourceType: "<IDP_SOURCE_TYPE>"  # MUST be set — the identity-resolution source_type your
                                   # upstream provider's connector seeds `persons` under (e.g. "ms-entra")
        externalIdClaim: "idp_sub" # the realm copies the upstream stable user id (idpSubClaim) into idp_sub
        config:                    # the Keycloak settings of the provider, as is
          issuer: "<UPSTREAM_ISSUER>"
          authorizationUrl: "<UPSTREAM_AUTHORIZATION_URL>"   # authorization_endpoint
          tokenUrl: "<UPSTREAM_TOKEN_URL>"                   # token_endpoint
          jwksUrl: "<UPSTREAM_JWKS_URL>"                     # jwks_uri
          useJwksUrl: "true"
          validateSignature: "true"
          clientId: "$(env:UPSTREAM_IDP_CLIENT_ID)"
          clientSecret: "$(env:UPSTREAM_IDP_CLIENT_SECRET)"
          defaultScope: "openid email profile"
    admins:                          # the admins of the tenant. A hook Job grants them `admin` on each install and upgrade
      - idp: "<IDP_ALIAS>"           # a provider alias of this tenant
        externalId: "<ADMIN_IDP_SUBJECT>"  # the value of the idpSubClaim of that provider for the person
        owner: true                  # also grants `owner`. Only an owner can add, change or remove a connector
    # settings:                      # optional: overrides of install values for this tenant only
    #   metricCatalog: { tenantMetricsEnabled: true }
    #   aiAssist: { enabled: true, adminOnly: false }
    #   frontend: { nav: { hide: ["zone:reports"], planned: [] } }

identityResolution:
  deploy: true                       # chart default — the authenticator's login-bootstrap resolve
                                     # only exists here (constructorfabric/insight#1960)
  replicaCount: 1
  databaseName: "identity"
  resources:
    requests: { cpu: 100m, memory: 128Mi }
    limits:   { cpu: 500m, memory: 512Mi }

frontend:                            # the web UI (dashboard)
  deploy: true                       # served through the gateway at / — no route of its own
  replicaCount: 1
```

To start from the chart's full defaults instead of typing the skeleton:

```sh
helm show values oci://ghcr.io/constructorfabric/charts/insight > values/umbrella.yaml
```

Fill each placeholder:

| Placeholder | What it should be |
|-------------|--------------------|
| `<TENANT_ID>` | The tenant UUID you generated in Step 0, in `authenticator.oidc.defaultTenantId` |
| `<CLICKHOUSE_HOST>` | ClickHouse host only — no port, no scheme; the skeleton's `port: 8123` supplies the port |
| `<MARIADB_HOST>` | MariaDB host only — no port; the skeleton's `port: 3306` supplies it |
| `<REDIS_HOST>` | Redis host only — no port; the skeleton's `port: 6379` supplies it |
| `<REDPANDA_BROKERS>` | The bootstrap string you composed in Step 0 — comma-separated `host:port` pointing at the internal Kafka API listener |
| `<AIRBYTE_NAMESPACE>` | Namespace of the Airbyte release from Step 0, for example `insight-infra`. Leave `""` if Airbyte shares the app namespace |
| `<ARGO_INSTANCE_ID>` | The `instanceID` your Argo workflow controller is pinned to — read it off the controller config map in Step 0. Leave empty (`""`) if the controller is unpinned, the common case |
| `<HOST>` | Public FQDN for the gateway route — the single entrance for both the UI and the APIs, for example `insight.example.com` |
| `<GATEWAY_NAME>` / `<GATEWAY_NAMESPACE>` | Name and namespace of the Gateway API `Gateway` from Prerequisites. TLS is not chart config anymore: terminate it at that Gateway's HTTPS listener — reference a TLS Secret in the listener's `certificateRefs`, or (with cert-manager's Gateway API support enabled, `config.enableGatewayAPI=true`) annotate the Gateway with `cert-manager.io/cluster-issuer: <issuer>` and let it mint the listener certificate |
| `<CLUSTER_ISSUER>` | A cert-manager `ClusterIssuer` in your cluster, for the authenticator's internal JWKS certificate. Self-signed is fine; the chart's `local-ca` default exists only in this repo's local sandbox |
| `<AUTHENTICATOR_CLIENT_SECRET>` | The secret you generated in Step 0 for the authenticator's client in the tenant realm |
| `<REALM>` | The realm name you chose in Step 0 |
| `<IDP_ALIAS>` / `<IDP_DISPLAY_NAME>` | The alias from Step 0, and the name the login page shows for the provider |
| `<IDP_SUB_CLAIM>` | The claim of the upstream provider that holds its stable user ID, for example `oid` for Entra ID |
| `<ADMIN_IDP_SUBJECT>` | The value of the `idpSubClaim` of the provider for the first admin of the tenant. With `idpSubClaim: oid` on Entra ID, this is the object ID, not `sub`. Get it from the administrator of the provider |
| `<UPSTREAM_ISSUER>` | The `issuer` of the upstream OIDC provider from Step 0 |
| `<UPSTREAM_AUTHORIZATION_URL>` / `<UPSTREAM_TOKEN_URL>` / `<UPSTREAM_JWKS_URL>` | The `authorization_endpoint`, `token_endpoint` and `jwks_uri` of the provider's discovery document from Step 0. Keycloak does not get them from `issuer`, and sign-in fails without them |
| `<IDP_SOURCE_TYPE>` | The identity-resolution `insight_source_type` your upstream provider's connector seeds `persons` under (e.g. `ms-entra`) — required, scopes the login-bootstrap resolve |

For infrastructure in the same cluster, use `<service>.<namespace>.svc.cluster.local`. Any resolvable host or IP also works.

Check these before installing:

- `identityResolution.deploy: true` is the chart default — leave it alone unless you have a specific reason to disable it. This is what the authenticator's login-bootstrap resolve actually depends on; `insight.validate` refuses to render without it.
- Set `tenants`. The chart requires it, and there is no auth-off switch. The chart takes the issuer and the callback of each tenant from the tenant entry (see "One host per tenant" in `deploy/gitops/README.md`). Set `sourceType` and `externalIdClaim` on each identity provider.
- Keep `keycloak.deploy: true` and `keycloakConfig.enabled: true`. The chart refuses to render without the broker.
- Create the Secret named in `authenticator.signingKeysSecret` before installing (Step 2). The chart does not generate it.

## Step 2 — Fill the secret files

### secrets/insight-db-creds.yaml

Create this Secret with the four datastore passwords and the ClickHouse sync user's password.
Use the current passwords for the datastores. Use only `[A-Za-z0-9._~-]` characters in the datastore passwords.
Generate the sync user's password once with `openssl rand -hex 16`.
If ClickHouse runs without a container memory limit, for example on its own VM, set `clickhouse.syncUser.totalMemoryBytes` before the upgrade. Otherwise the `clickhouse-databases` hook stops the upgrade.

```yaml
apiVersion: v1
kind: Secret
metadata: { name: insight-db-creds, namespace: insight }
type: Opaque
stringData:
  clickhouse-password:   "CHANGE_ME"   # password of clickhouse.username -> hooks only
  clickhouse-sync-password: "CHANGE_ME"
  clickhouse-presentation-password: "CHANGE_ME" # user `presentation`       -> Analytics
  clickhouse-connectors-password:   "CHANGE_ME" # user `insight_connectors` -> Connectors
  clickhouse-identity-password:     "CHANGE_ME" # user `insight_identity`   -> Identity Resolution
  clickhouse-reconcile-password:    "CHANGE_ME" # user `insight_reconcile`  -> reconcile sweep
  clickhouse-v3-password:           "CHANGE_ME" # user `insight_v3`         -> insight-v3-core (when deployed)
  clickhouse-v3-reader-password:    "CHANGE_ME" # user `insight_v3_reader`  -> insight-v3-core (when deployed)
  mariadb-password:      "CHANGE_ME"   # MariaDB app-user password    -> Analytics + Identity
  mariadb-root-password: "CHANGE_ME"   # password of the account literally named `root` -> identity-DB init hook
  redis-password:        "CHANGE_ME"   # Redis password               -> Authenticator + insight-v3-core
  keycloak-db-password:  "CHANGE_ME"   # password of the `keycloak` MariaDB login -> Keycloak
```

If those passwords already live in Secrets in your infrastructure namespace, copy them across instead of retyping them:

```sh
# each password lives in a Secret in its own datastore's namespace — they need not be the same namespace
kubectl -n <clickhouse-ns> get secret <ch-secret>         -o jsonpath='{.data.<ch-key>}'    | base64 -d; echo   # clickhouse-password
kubectl -n <mariadb-ns>    get secret <maria-secret>      -o jsonpath='{.data.<app-key>}'   | base64 -d; echo   # mariadb-password (app user)
kubectl -n <mariadb-ns>    get secret <maria-root-secret> -o jsonpath='{.data.<root-key>}'  | base64 -d; echo   # mariadb-root-password
kubectl -n <redis-ns>      get secret <redis-secret>      -o jsonpath='{.data.<redis-key>}' | base64 -d; echo   # redis-password
```

Paste each decoded value into the matching field.

> **Never label this Secret `app.kubernetes.io/managed-by: Helm`.** The chart reads the label's *absence* as "bring your own" and composes `insight-analytics-config` and `insight-identity-resolution-config` from your values; with the label Helm claims ownership of a Secret it did not create and the install aborts with `invalid ownership metadata`.

### secrets/insight-authenticator-signing-keys.yaml

Generate the authenticator's ES256 (EC P-256) gateway-JWT key as PKCS#8 and create the Secret — the chart does not generate it:

```sh
openssl ecparam -name prime256v1 -genkey -noout | openssl pkcs8 -topk8 -nocrypt -out current.pem
kubectl create secret generic insight-authenticator-signing-keys \
  --namespace insight --from-file=current.pem \
  --dry-run=client -o yaml > secrets/insight-authenticator-signing-keys.yaml
```

### secrets/insight-keycloak-admin.yaml

The bootstrap admin of Keycloak. Keycloak creates this admin at its first start.

```yaml
apiVersion: v1
kind: Secret
metadata: { name: insight-keycloak-admin, namespace: insight }
type: Opaque
stringData:
  username: "admin"
  password: "CHANGE_ME"   # openssl rand -hex 24
```

### secrets/insight-keycloak-config.yaml

The `keycloakConfig` Job reads this Secret. It signs in to Keycloak as the admin above and fills the `$(env:...)` placeholders of the realm file.

```yaml
apiVersion: v1
kind: Secret
metadata: { name: insight-keycloak-config, namespace: insight }
type: Opaque
stringData:
  KEYCLOAK_USER: "admin"                                    # the same admin as insight-keycloak-admin
  KEYCLOAK_PASSWORD: "CHANGE_ME"
  INSIGHT_AUTHENTICATOR_CLIENT_SECRET: "<AUTHENTICATOR_CLIENT_SECRET>"   # the same value as authenticator.oidc.clientSecret
  UPSTREAM_IDP_CLIENT_ID: "<client ID from your identity provider>"
  UPSTREAM_IDP_CLIENT_SECRET: "<client secret from your identity provider>"
```

Do not put a tenant UUID in this Secret. Each tenant realm takes its UUID from `tenants`.

### The tenant realm

The chart renders the realm of each tenant from `tenants` (Step 1). You write no realm file. The realm holds:

- the `insight` claim scope and the `insight-authenticator` client, with the redirect URI `https://<host>/auth/callback`;
- the identity providers of the tenant, each with three mappers: the tenant pin, the `idp_sub` stamp and the `idp_sub_alias` stamp;
- the attribute `frontendUrl`, so the issuer of the realm is `https://<host>/kc/realms/<realm>`.

The login page of the realm lists every identity provider of the tenant. It does not redirect to one provider. Each tenant has its own Keycloak users, so one e-mail in the providers of two tenants gives two users.

A `github` provider has no ID token. Its `idp_sub` mapper reads the field `id` of the GitHub user profile. This number does not change when the user renames the account. Do not set `idpSubClaim: login` for GitHub: a user can change the login. A GitHub provider entry needs only `clientId` and `clientSecret` in `config`.

`tenants[].settings` overrides these install values for one tenant:

| Tenant key | Install value | Read by |
|---|---|---|
| `metricCatalog.tenantMetricsEnabled` | `analytics.metricCatalog.tenantMetricsEnabled` | analytics |
| `aiAssist.enabled` | `analytics.aiAssist.enabled` | analytics (`/v1/ai/config`) |
| `aiAssist.adminOnly` | `analytics.aiAssist.adminOnly` | analytics (`/v1/ai/config`) |
| `frontend.nav.hide` | `frontend.nav.hide` | SPA, through `/auth/me` |
| `frontend.nav.planned` | `frontend.nav.planned` | SPA, through `/auth/me` |

A key that the tenant does not set keeps the install value. A tenant list replaces the install list; an empty list is a value. `frontend.nav.*` changes only the menu of the SPA: the API still serves a hidden zone to a person who has access to it. Do not use `hide` as an access control. Another key stops the render. The SPA also shows `tenants[].displayName` as the title of the browser tab. A change of the analytics keys does not restart analytics: run `kubectl rollout restart deploy/<release>-analytics`. A change of `displayName` or `frontend` restarts the authenticator.

Write each provider secret in `config` as a `$(env:...)` placeholder, and put its value in `insight-keycloak-config`. Do not write `$(env:...)` in a YAML comment: the Job substitutes comments too, and an unknown name stops the import.

## Step 3 — Create the namespaces and apply the secrets

```sh
kubectl create namespace insight
kubectl -n insight apply -f secrets/

# verify
kubectl -n insight get secret insight-db-creds insight-authenticator-signing-keys insight-keycloak-admin insight-keycloak-config
```

Check for six keys in `insight-db-creds` and one key (`current.pem`) in `insight-authenticator-signing-keys`.

The chart creates the `insight-connector-secrets` namespace for the connector Secrets that the connectors service writes. Its name is the release namespace followed by `-connector-secrets`. `helm uninstall` keeps this namespace, so the connector Secrets survive a reinstall.

Do **not** copy Airbyte's own `airbyte-auth-secrets` into `insight`. The reconcile loop and the airbyte-sync workflows read it from Airbyte's namespace at run time — that is what `airbyte.namespace` in Step 1 is for, and the chart renders a Role/RoleBinding there granting `get` on that one Secret. A copy would freeze credentials Airbyte regenerates on reinstall.

## Step 4 — Install with Helm

Install the umbrella chart against your values file:

```sh
helm upgrade --install insight oci://ghcr.io/constructorfabric/charts/insight \
  -n insight -f values/umbrella.yaml --wait=legacy --timeout 15m
```

- Add `--version <x.y.z>` to pin a chart release; omit it for the latest published one.
- `--wait=legacy --timeout 15m` waits for Kubernetes resources that the legacy readiness checks cover.
- The install also runs the `insight-clickhouse-migrate` hook Job. It applies `src/ingestion/scripts/migrations/*.sql` and the guarded heals that ALTER an already-created bronze, staging or silver table; the `insight-clickhouse-databases` hook creates the databases themselves. It pre-creates nothing and builds no dbt models — a connector sync does that, gold included — so it stays short on a cluster with real data. It fires on **every** upgrade (gated by `clickhouse.runMigrations`, default `true`) and a failure fails the upgrade; a failure points at Bronze/Silver schema or data. It refuses, before changing anything, a warehouse still holding relation shapes older than every release it upgrades from, and names them: deploy umbrella 0.7.232 first, then this release.
- Before an upgrade that changes the Keycloak minor version, back up the Keycloak database: see [Keycloak upgrade](../docs/operations/KEYCLOAK-UPGRADE.md).
- With `clickhouse.provisionAccess: false`, run these grants before the upgrade that adds the table `ingestion_history.connector_removals`. ClickHouse accepts them before the table exists. Without the first grant, every silver build fails. Without the second grant, reconcile removes no connector, so a deleted connector continues to sync. Replace `insight_sync` with your `clickhouse.syncUser.username` value. On a cluster without a replicated user directory, run them on every replica.

  ```sql
  GRANT SELECT ON ingestion_history.connector_removals TO insight_sync;
  GRANT SELECT, INSERT ON ingestion_history.connector_removals TO insight_reconcile_rw;
  ```

- With `clickhouse.createDatabases: false`, no job creates that table before the upgrade. Silver builds fail from the upgrade until the `insight-clickhouse-migrate` hook creates it.
- If you keep your own copy of the Grafana values, add the alert rule `insight-connector-removal-not-rebuilt` from [`deploy/gitops/system/grafana/values.yaml`](gitops/system/grafana/values.yaml) to it. The upgrade of this chart does not change your copy. This rule is the only alert for a removed connector that analytics still counts because its rebuild fails.
- Before the upgrade that removes the analytics custom-metric API, save the custom metrics that you want to keep: `GET /api/analytics/v1/metrics/export` with an admin token. The analytics migration deletes all custom metrics, and the new release has no route to import them again.
- The release that adds the `owner` role lets only an owner add, change or remove a connector. In the values of the same upgrade, set `owner: true` on one entry or more of `tenants[].admins` in each tenant. Until the values name an owner, nobody can add, change or remove a connector. Existing connectors continue to sync. The person must have the `admin` role: the hook Job grants `admin` to a person who never held it.

  After this upgrade, list the active owners of each tenant with an admin token: `GET /api/identity/v1/person-roles?role=a4d11000-0000-4000-8000-000000000003&active=true`. Each of them must be a person that the values name. The hook Job logs one line for each owner that it grants, with the `person_id`. If a line has the event `tenant_owner_seeded_on_operator_binding`, check that owner first.

  Only an owner can revoke `owner`, and nobody can revoke the last owner of a tenant. If the only owner is the wrong person:

  1. In the values, set `owner: true` on the entry of a second person, with the account of that person.
  2. Run the upgrade.
  3. Let the second owner revoke `owner` from the wrong person: `DELETE /api/identity/v1/person-roles/<person_role_id>`.
  4. Remove `owner: true` from the entry of the wrong account.

  A tenant role with the name `owner` gets the name `owner-<role id>`. Its assignments stay.
- `--wait=legacy` does not wait on Certificates. If the authenticator and analytics stay in `ContainerCreating`, check the Certificate with `kubectl -n insight describe certificate insight-authenticator-authn-tls`.

## Step 5 — Verify the install

Run all four checks:

```sh
kubectl -n insight get pods
  # expect insight-gateway, -authenticator, -analytics, -identity-resolution, -frontend
  # and -keycloak all Running

kubectl -n insight get secret insight-analytics-config insight-authenticator-config insight-identity-resolution-config
  # the chart composes these from insight-db-creds

helm -n insight history insight
  # the ClickHouse migration runs as a post-install/post-upgrade hook Job; Helm deletes it
  # on success (hook-delete-policy: hook-succeeded), so "no jobs found" is the healthy
  # state — Step 4 exiting 0 is the pass signal. On failure the Job survives:
  #   kubectl -n insight logs job/insight-clickhouse-migrate

kubectl -n insight get cronworkflow
  # expect two: insight-reconcile-loop (provisions Airbyte sources/connections)
  # and insight-data-quality (ingestion.dataQuality.enabled, default true)
```

Then open `https://<HOST>` — the host from Step 1. Confirm that the login goes to Keycloak at `https://<HOST>/kc`, then to your identity provider. If the `keycloakConfig` hook failed, read its log: `kubectl -n insight logs job/insight-keycloak-config`.

### Where the logs go

On a default install no log collector is configured (`global.observability.otlp.endpoint` is empty), and the umbrella never installs one. Every pod then writes its log lines to its own standard output/error and nowhere else; read them with `kubectl -n insight logs deploy/<service>` (ingestion workflow pods are not Deployments — read those with `kubectl -n insight logs <workflow-pod>` while the pod is retained). The five gears services emit JSON (one object per line), governed by two install-wide knobs: `global.observability.logs.level` (`info` by default) and `global.observability.logs.format` (`json` by default; set `text` for human-readable lines, at the cost of any collector's level parsing). The ingestion workflow pods' Python steps emit the same JSON shape, governed by the same `global.observability.logs.level` knob (handed to them as the platform ConfigMap's `INSIGHT_LOG_LEVEL`); only the gateway and frontend keep formats of their own for now (constructorfabric/insight#2488 tracks converging them).

A line a gears service writes while handling a request carries, in its `spans` chain under the `log_ctx` entry:

- `correlation_id` — echoed from the `X-Correlation-Id` the request arrived with (on `/api` routes the gateway mints it as sole author and logs the same value as `correlation_id`, so one id joins the edge and every service); a request without one falls back to its `x-request-id`;
- `tenant_id` — present only on authenticated requests;
- `service` and `version` — from the service's `opentelemetry.resource` config (`service_name` and the `service.version` attribute, which the chart sets to the image tag) — the same identity traces carry.

Startup lines carry none of these yet — that requires a gears toolkit change, tracked in constructorfabric/insight#2488.

Background work names its tenant with the same field, `tenant_id`:

- A line of identity-resolution background work for one tenant (persons sync, persons seed, tenant admin seed) carries `tenant_id` in its `log_ctx` span.
- A line of an ingestion step (sync, dbt, data quality, reconcile) carries the install tenant from `authenticator.oidc.defaultTenantId`. Python steps write it as `fields.tenant_id`. Reconcile writes it as a top-level `tenant_id`.
- Each ingestion workflow pod carries the label `insight.cyberfabric.com/tenant`. The bundled Alloy copies it to the Loki label `tenant_id`, so dbt and shell lines are labelled too. Example query: `{namespace="insight", tenant_id="<tenant>"}`.
- A data-quality finding names one tenant in `fields.tenant_id`. The emitter counts the failing rows of a check per `insight_tenant_id` in its `dbt_test__audit` relation and writes one finding per tenant. Each tenant of the install that has no failing rows gets a passing finding, so its alert resolves. A check whose rows have no tenant column reports the install tenant.

> **Upgrade note for your own data-quality alerts:** a data-quality run now writes one finding for each tenant, and a passing finding for each tenant without failing rows. An alert rule on `data_quality_finding` that does not group by the tenant of the finding merges the tenants into one series. Then the passing finding of one tenant can hide the failing finding of another tenant. Before the upgrade, update the configuration that you keep outside this chart:
>
> 1. In each alert rule on `data_quality_finding`, extract `finding_tenant_id="fields.tenant_id"` and add `finding_tenant_id` to the `by` clause. Do not extract it as `tenant_id`: the pod stream label `tenant_id` (step 3) holds the install tenant, and LogQL renames a parsed label with the same name to `tenant_id_extracted`.
> 2. In the notification route of these alerts, add `finding_tenant_id` to `group_by`.
> 3. In your Alloy (or other log collector) pod discovery, copy the pod label `insight.cyberfabric.com/tenant` to the Loki label `tenant_id`.
>
> The sample configuration in `deploy/gitops/system/` already does these three steps.

No token, session credential or personal data is reachable from a log line: values a service must hold but never say (session credentials, IdP tokens, client secrets, store passwords, addresses) render as a `<redacted>` marker, and each service's own test suite carries seeded-leak tests that fail where a leaking line is written. One check, `scripts/ci/logging_bar.py`, reports every service against this bar (shape, level, fields, leaks) on each pipeline run.

## Step 6 — Configure connectors (optional)

Configure connectors after the app is up. Each connector is a single Kubernetes Secret; the `insight-reconcile-loop` CronWorkflow discovers it and provisions the Airbyte source automatically, so there is nothing else to run. The label `insight.cyberfabric.com/tenant` of the Secret names its tenant; a Secret without it in the `insight` namespace belongs to the install tenant.

See [deploy/CONNECTORS.md](./CONNECTORS.md) for the connector list and a copy-paste Secret for each.

## Step 7 — Seed demo data (test stands only)

A freshly installed stand holds no people, so every login is refused and every dashboard reads "No data". On a **test** stand you can populate it with a 25-person demo organisation and per-team activity:

```sh
./src/ingestion/tools/seed/seed-stand.sh -n insight --email you@example.com
```

The script reads this stand's own coordinates — infrastructure hosts from the `<release>-platform` ConfigMap, the tenant and identity database from `insight-identity-resolution-config`, the image from `ingestion.seedImage` — and runs the seeder as a one-shot Job on that image. Nothing is hand-edited, no credential passes through the shell, and it runs as the application MariaDB user rather than root. `--dry-run` prints the Job it would apply; `--step identity` seeds only the roster.

Two things it cannot do for you: a user with the `--email` address must already exist in your upstream identity provider (the authenticator resolves people by the email claim), and the ClickHouse schema must exist already — that is Step 4's migration hook.

This is demo data. The seeder refuses a tenant that already holds `persons` rows it did not write, so pointing it at a stand carrying real identity data fails instead of mixing the two. See [the seeder's README](../src/ingestion/tools/seed/README.md) for the full flag list.

## Appendix — Reference

### values/umbrella.yaml placeholders

| Placeholder | Field(s) | Notes |
|-------------|----------|-------|
| `<TENANT_ID>` | `authenticator.oidc.defaultTenantId`, `tenants[].tenantId` | Generated in Step 0; a lowercase UUID |
| `<CLICKHOUSE_HOST>` | `clickhouse.host` | Always external; port fixed at `8123` in the file |
| `<MARIADB_HOST>` | `mariadb.host` | Always external; port fixed at `3306` |
| `<REDIS_HOST>` | `redis.host` | Always external; port fixed at `6379` |
| `<REDPANDA_BROKERS>` | `redpanda.brokers` | Always external; a single comma-separated `host:port` string, not a host/port pair. `9093` for the `redpanda/redpanda` chart's internal listener — read yours in Step 0 |
| `<AIRBYTE_NAMESPACE>` | `airbyte.namespace` | Namespace of the Airbyte release; `""` = app namespace. Drives the computed `apiUrl` and where the jobs read `airbyte-auth-secrets` |
| `<ARGO_INSTANCE_ID>` | `ingestion.reconcile.argoInstanceId` | Match the controller's configured `instanceID` (Step 0); empty if unpinned |
| `<HOST>` | `gateway.route.host` | Public FQDN on the gateway's HTTPRoute, the only one the chart publishes (`/` → UI, `/api/*` → Analytics/Identity) |
| `<GATEWAY_NAME>` / `<GATEWAY_NAMESPACE>` | `gateway.route.parentRef.name`/`namespace` | The Gateway API `Gateway` the route attaches to; TLS terminates at its HTTPS listener, not in this chart |
| `<CLUSTER_ISSUER>` | `authenticator.tlsDiscovery.issuerRef.name` | A cert-manager `ClusterIssuer` that exists in your cluster; internal cert, so self-signed is fine |
| `<AUTHENTICATOR_CLIENT_SECRET>` | `authenticator.oidc.clientSecret`, `INSIGHT_AUTHENTICATOR_CLIENT_SECRET` in `insight-keycloak-config` | The secret of the `insight-authenticator` client in each tenant realm. Both places hold the same value. The authenticator is the only OIDC client of the broker — the frontend does not register one |
| `<IDP_SOURCE_TYPE>` | `tenants[].identityProviders[].sourceType` | The identity-resolution source_type your upstream provider's connector seeds `persons` under; required, no default |
| `<IDP_ALIAS>` | `tenants[].identityProviders[].alias`, the upstream redirect URI | The alias of your provider in the tenant realm, for example `entra` |
| `<ADMIN_IDP_SUBJECT>` | `tenants[].admins[].externalId` | The value of the `idpSubClaim` of the provider `<IDP_ALIAS>` for the first admin, for example the Entra object ID with `idpSubClaim: oid` |
| `<REALM>` | `tenants[].realm`, the upstream redirect URI | The Keycloak realm of the tenant, for example `acme` |

Other notable (non-placeholder) settings in this file:

- Image tags are omitted deliberately. Each subchart renders `image.tag | default .Chart.AppVersion`, so a chart release already carries a tested set of product images. Set `<service>.image.tag` only to pin one service to a different build.
- `credentials.deploymentMode: helm` and `credentials.autoGenerate: true` — this enables the "bring your own" credentials path, where the chart keeps a labelless `insight-db-creds` Secret instead of generating random passwords.
- `identityResolution.deploy: true` — the chart default; don't flip it off.
- `authenticator.oidc.provisionOnLogin` — **First login provisioning.** Off by
  default. A person can sign in only once `persons` holds a `value_type='id'`
  row binding their IdP external id to a person, and that row is written by the
  nightly persons-seed, which groups accounts **by e-mail**. A roster member
  whose directory publishes no address therefore never gets one: they
  authenticate at the IdP and are still refused, until an operator binds them by
  hand in Manage → Identities. Turning this on lets identity mint the person
  during the login itself. It widens who may **enter**, not who **exists** —
  identity mints only for an account a connector has already observed, refuses
  one the source has closed, refuses one an operator excluded as not-a-person,
  and writes only under the tenant of the sign-in. The minted person carries
  the source-native id alone until the next seed run attaches the roster's name
  and org placement to it.
- `authenticator.tlsDiscovery.issuerRef.name` — the cert-manager `ClusterIssuer` the JWKS-discovery Certificate is issued from. Always set this: the chart ships `local-ca`, which is the self-signed root that `make bootstrap-cert-manager ENV=local` creates for the local k3s sandbox, not anything a real cluster has.
- There is no auth-off toggle anywhere in this chart. `tenants` is required. The chart refuses `authenticator.oidc.issuerUrl`, `redirectUri`, `sourceType` and `externalIdClaim`, and names the replacement in the error.
- The Keycloak broker is required. The chart refuses to render unless `keycloak.deploy` and `keycloakConfig.enabled` are both `true`. A direct connection from the authenticator to an upstream provider is not supported: its tokens carry no `tenant_id` claim, and the authenticator refuses them.

### Where insight-v3-core runs

`global.insightV3Core.deploy: true` turns insight-v3-core on. It runs as a second gear in the analytics pod, with its settings under `analytics.v3`. The gateway sends `/api/v3` to analytics port 8081 as `/v3`, and `/mcp/v3` to analytics port 8086.

The ClickHouse users, the MariaDB database and the `insight-v3-core-config` Secret are the same as for the standalone service of earlier releases. The gear uses the gateway settings of analytics.

In the analytics pod, one MCP server on port 8086 serves `/mcp` and `/mcp/v3`. A token sees only the tools its scopes allow: `query_sql` needs `mcp:query`, and the v3 tools need `mcp:author` and the admin role. The v3 tools are on when both `global.insightV3Core.deploy` and `global.mcp.enabled` are on. `global.mcp.querySql: false` turns off `query_sql` only. The server mounts a path only when a tool set serves it, and the chart refuses `global.mcp.enabled` with no tool set.

The standalone pod `<release>-v3-core` is removed. The chart refuses the top-level `insightV3Core` block and `global.insightV3Core.inAnalytics: false`. To move an install that still runs the standalone pod:

1. On a release that has `global.insightV3Core.inAnalytics`, copy these keys from `insightV3Core` to `analytics.v3`: `existingSecret`, `migrateEnvSecret`, `clickhouseLogin`, `serviceKey` and `alerts`. The gear uses `global.mcp.allowInsecurePrivateNetwork`.
2. Set `global.insightV3Core.inAnalytics: true`. Make sure that analytics serves `/api/v3`. To roll back, set it to `false`.
3. In the change that upgrades to this release, move `databaseName` and `clickhouseReaderUsername` from `insightV3Core` to `analytics.v3`, then delete the `insightV3Core` block.
4. This release accepts `inAnalytics: true` and ignores it. Delete the key after the upgrade.

### secrets/insight-db-creds.yaml keys

| Key | Meaning | Consumed by |
|-----|---------|--------------|
| `clickhouse-password` | Password of the `clickhouse.username` account | The init and migrate hooks only |
| `clickhouse-sync-password` | Hex password of `clickhouse.syncUser.username`. Generate it once. | Bronze, dbt, identity seed, connector checks, and data-quality checks |
| `clickhouse-presentation-password` | Password of the `presentation` user. It reads gold, silver and identity, and writes usage events. | Analytics |
| `clickhouse-connectors-password` | Password of the `insight_connectors` user. It reads the sync history, bronze, and the query log. | Connectors |
| `clickhouse-identity-password` | Password of the `insight_identity` user. It reads `identity.identity_inputs` and writes `identity.identity_persons` through its staging tables. | Identity Resolution |
| `clickhouse-reconcile-password` | Password of the `insight_reconcile` user. It writes `ingestion_history.sync_events` and reads bronze. | Reconcile sweep |
| `clickhouse-v3-password` | Password of the `insight_v3` user. It creates, writes and drops dataset tables in `insight_datasets`. Required when insight-v3-core is deployed. | insight-v3-core |
| `clickhouse-v3-reader-password` | Password of `analytics.v3.clickhouseReaderUsername`. Every metric query runs as this user. Required when insight-v3-core is deployed: the service does not start without it. | insight-v3-core |
| `mariadb-password` | MariaDB app-user password | Analytics + Identity |
| `mariadb-root-password` | Password of the account literally named `root` — the hook runs `mariadb -uroot` and no values key renames it. A wrong one surfaces as `MariaDB did not become reachable within 2 minutes`, not as an auth error | identity-DB init hook |
| `redis-password` | Redis password | Authenticator + insight-v3-core |
| `keycloak-db-password` | Password of the `keycloak` MariaDB login | Keycloak |

Recall: this Secret must never carry an `app.kubernetes.io/managed-by: Helm` label.

### secrets/insight-authenticator-signing-keys.yaml keys

One required key, `current.pem`: the active ES256 (EC P-256) signing key, unencrypted PKCS#8 PEM.

### secrets/insight-keycloak-config.yaml keys

| Key | Meaning |
|-----|---------|
| `KEYCLOAK_USER` / `KEYCLOAK_PASSWORD` | The Keycloak admin the `keycloakConfig` Job signs in as |
| `INSIGHT_AUTHENTICATOR_CLIENT_SECRET` | The secret of the `insight-authenticator` client; equal to `authenticator.oidc.clientSecret` |
| One key for each other `$(env:...)` placeholder in `tenants` | For example `UPSTREAM_IDP_CLIENT_ID` and `UPSTREAM_IDP_CLIENT_SECRET` |
