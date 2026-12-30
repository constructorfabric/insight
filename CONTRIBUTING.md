# Contributing to Insight

Two deployment paths — Docker Compose for day-to-day dev, Kubernetes
when you need Airbyte / Argo Workflows. Both share a single first-run
wizard at [`deploy/compose/insight-init.sh`](deploy/compose/insight-init.sh).

Open a PR after reading [AGENTS.md](AGENTS.md).

## Contents

1. [Quick start](#quick-start)
2. [Prerequisites](#prerequisites)
3. [Deployment paths](#deployment-paths)
   - [Docker Compose (default)](#docker-compose-default)
   - [Kubernetes — interactive](#kubernetes--interactive)
   - [Kubernetes — non-interactive (CI)](#kubernetes--non-interactive-ci)
4. [What's in the compose stack](#whats-in-the-compose-stack)
5. [Compose configuration](#compose-configuration)
   - [First-run wizard + re-runs](#first-run-wizard--re-runs)
   - [External MariaDB / ClickHouse](#external-mariadb--clickhouse)
   - [Frontend modes](#frontend-modes)
   - [Local dev auth (Keycloak)](#local-dev-auth-keycloak)
   - [Backend image fallback (ghcr)](#backend-image-fallback-ghcr)
   - [Settings reference (`.env.compose`)](#settings-reference-envcompose)
6. [Daily workflow](#daily-workflow)
   - [Edit code](#edit-code)
   - [Auto-reload mechanic](#auto-reload-mechanic)
   - [Common operations](#common-operations)
   - [Live ClickHouse tests](#live-clickhouse-tests)
7. [Seeding](#seeding)
   - [Compose](#compose)
   - [Kubernetes](#kubernetes)
8. [Dev auth chain (Keycloak)](#dev-auth-chain-keycloak)
9. [Troubleshooting](#troubleshooting)
10. [Code style and reviews](#code-style-and-reviews)

---

## Quick start

Clone, run one command, answer four prompts, get a fully populated
stack:

```bash
git clone https://github.com/constructorfabric/insight.git
cd insight
./dev-compose.sh up
```

First-run wizard prompts (Enter accepts defaults):

| Prompt | Default | Effect |
| --- | --- | --- |
| Use local MariaDB? | Y | Compose starts mariadb on :3306 |
| Use local ClickHouse? | Y | Compose starts clickhouse on :8123 |
| `DEV_USER_EMAIL` | `dev@company.nonpresent` | Keycloak login (realm roster anchor) and dev-team lead in the seed roster |
| Frontend mode | `1` (ghcr) | Pulls the published `insight-frontend:latest` image |

Then the script builds host artefacts, brings up the stack, auto-seeds
the demo dataset (25 persons + ~24k ClickHouse rows across 16 silver
tables). First run: ~5–15 min cold Rust compile; subsequent runs reuse
the Cargo cache and finish in seconds.

Open <http://localhost:3000>. `dev@company.nonpresent` leads the dev
team; CEO sees the whole org tree. To use CEO more set email to `email_ceo@company.nonpresent`.

> **Stuck after pulling an update?** The compose stack runs full auth
> (Keycloak → authenticator → nginx gateway → downstream JWT verification;
> no `auth_disabled`). If a stale local config trips it up, wipe and
> regenerate: `rm -f .env.compose && ./dev-compose.sh up` re-runs the
> first-run wizard, and `./dev-compose.sh prune` additionally clears the
> containers + volumes for a clean slate.

---

## Prerequisites

**Compose path** — Docker and `uv`:

| Tool | Min | Install |
| --- | --- | --- |
| Docker Engine | 24+ | Docker Desktop / OrbStack / distro package |
| docker compose v2 | 2.20+ | bundled with Docker Desktop/OrbStack |
| uv | any | `brew install uv` / [installer](https://docs.astral.sh/uv/getting-started/installation/) — `dev-compose.sh` uses it to generate the Keycloak realm |
| git | any | xcode-select / apt / winget |

No Rust / Node / pnpm on the host — every build runs in a
builder container.

**K8s path** — also `kubectl`, Helm 4, `kubeseal`, `yq`, `jq`, plus a
local cluster (OrbStack with Kubernetes / k3d / kind / minikube). No
frontend checkout needed — the umbrella chart pulls
`ghcr.io/constructorfabric/insight-frontend:<tag>` from GHCR.

**Frontend checkout** — only needed for compose with
`FRONTEND_MODE=dev` (Vite HMR) or `built` (host-built dist). The
default mode (`ghcr`) pulls the published image and builds nothing. Both
other modes run against `src/frontend` in this checkout, and neither needs
Node on the host — the `dev` and `build` containers run pnpm themselves.

---

## Deployment paths

| Path | Driver | Use when |
| --- | --- | --- |
| **compose** | `./dev-compose.sh up` | Day-to-day backend / frontend work. Default. |
| **k8s** | `cd deploy/gitops && make deploy ENV=local` | Testing the published umbrella; Airbyte / Argo work; real cluster shape. |

Both share the same wizard so the MariaDB / ClickHouse / tenant /
dev-email answers are identical across them.

### Docker Compose (default)

Covered by the [Quick start](#quick-start). See also
[Compose configuration](#compose-configuration) for the post-wizard
knobs and [Daily workflow](#daily-workflow) for the edit-build loop.

Use an explicit instance when worktrees may contain different database
migrations:

```bash
./dev-compose.sh up --instance=main
./dev-compose.sh up --instance=metric-drilldown
./dev-compose.sh up --instance=worktree
```

The instance scopes Compose containers, networks, and named volumes under
`insight-<name>`. Pass the same option to `down`, `build`, `seed`, and
`prune`. `worktree` derives the name from the checkout directory, so the
same command can be used in every worktree. The default remains `insight`.
Instances do not isolate published host ports, so stop the active instance
before starting another. Standard Compose commands target an instance with
`docker compose -p insight-<name> …`.

### Kubernetes — interactive

```bash
cd deploy/gitops
make deploy ENV=local
# or, if your kubeconfig lives elsewhere:
KUBECONFIG=/path/to/config.yaml make deploy ENV=local
```

`kubectl` / `helm` / `kubeseal` all honour `$KUBECONFIG`; the wizard
prints which file it's reading at startup so you can abort and retry
with a different one if the context list looks wrong.

On first run the wizard generates (and gitignores) the local artifacts:

- `environments/local/inventory.yaml` (cluster topology + toggles)
- `environments/local/values.yaml` (umbrella overlay)
- `secrets-store.yaml` (cleartext for the seal step)
- `environments/local/.env.local` (Airbyte setup creds — only when
  `system.airbyte=true`)

Then the chain runs: `bootstrap → resolve-local-ingress → fetch-cert → seal →
system → keycloak-realm → deploy-app`. Subsequent runs skip the wizard
and reconcile the stack.

K8s and compose can coexist — disjoint host ports by default. Demo-data
seeding on k8s is one command
(`src/ingestion/tools/seed/seed-stand.sh`, printed by the wizard).

### Kubernetes — non-interactive (CI)

The wizard refuses without a TTY. For CI / scripted runs, pre-populate
the four files the wizard would have generated; `make deploy ENV=local`
skips the wizard whenever `environments/local/inventory.yaml` exists.

```bash
cd deploy/gitops

# 1. Inventory: cluster topology + bootstrap/system toggles.
cp environments/local/inventory.yaml.template environments/local/inventory.yaml
# Edit:
#   kubeContext: <ctx>                       # required
#   bootstrap.{envoyGateway,certManager,sealedSecrets}: true|false
#   system.{airbyte,argoWorkflows,redpandaConsole,loki,alloy,grafana}: true|false

# 2. Umbrella overlay: image tags / OIDC / tenant id / L2 hosts.
cp environments/local/values.yaml.template environments/local/values.yaml
# Edit:
#   authenticator.oidc.defaultTenantId: <UUID>  # the install's tenant; external DBs: the seeded one
#   keycloak.deploy: true                    # the identity broker; required
#   <l2>.host / <l2>.port                    # only when <l2>.deploy=false
# The `__INGRESS_LB_IP__` placeholder (authenticator.hostAliases) is filled after bootstrap by
# `make resolve-local-ingress ENV=local` (also part of `make deploy ENV=local`).
# If the Envoy data-plane Service has no LoadBalancer address, replace it
# by hand in environments/local/values.yaml with a reachable ingress address.

# 3. Cleartext secret store (read by `make seal`, never committed).
cp secrets-store.yaml.template secrets-store.yaml
# Edit each `insight-local-*-creds:` block, replacing REPLACE_* with real passwords.

# 4. Airbyte setup creds — only when inventory.system.airbyte=true.
cat > environments/local/.env.local <<'EOF'
AIRBYTE_SETUP_EMAIL=admin@example.com
AIRBYTE_SETUP_ORG=Insight
EOF

# 5. Run the chain.
KUBECONFIG=/path/to/config.yaml make deploy ENV=local
```

Idempotent — re-running on a converged cluster is near-noop. For CI
"exit 0 on a fresh cluster" is the smoke check; helm's `--wait` ensures
every Deployment is Ready before the chain returns.

---

## What's in the compose stack

```text
┌──────────────────────────────────────────────────────────────────────┐
│  Frontend (FRONTEND_MODE=dev|built|ghcr)                             │
│  Vite dev (HMR) / nginx+dist / ghcr image — port 3000                │
├──────────────────────────────────────────────────────────────────────┤
│  Backend                                                              │
│  gateway (nginx :8080)  analytics (Rust :8081)                       │
│  identity-resolution (Rust :8086)                                    │
│  authenticator (Rust :8083/:8093)  keycloak (:8085, dev IdP)         │
├──────────────────────────────────────────────────────────────────────┤
│  Infra                                                                │
│  MariaDB :3306  ClickHouse :8123/:9000  Redis :6379  Redpanda :19092…│
└──────────────────────────────────────────────────────────────────────┘
```

Every web service publishes a host port; override `*_PORT` in
`.env.compose` if you have conflicts.

Does **not** ship Airbyte or Argo Workflows — those need k8s. Use the
[Kubernetes path](#kubernetes--interactive).

---

## Compose configuration

### First-run wizard + re-runs

`.env.compose` is generated by the wizard on first `up`. Re-run by
deleting it (or `./dev-compose.sh prune`). Hand-edit afterwards — the
wizard only runs when the file is missing.

### External MariaDB / ClickHouse

Answer **N** to the relevant wizard prompt; the wizard asks for host /
port / user / password, then probes connectivity:

- **MariaDB** — spins up a transient `mariadb:11.4` container, runs
  `SELECT 1`. Bad credentials abort the wizard.
- **ClickHouse** — host-side `curl` against the HTTP interface. Same
  fail-fast. It must be standalone: `./dev-compose.sh up` refuses
  `CLICKHOUSE_CLUSTER_MODE=true` (`refuse_cluster_mode`); a clustered
  warehouse is a chart stand, seeded with
  `src/ingestion/tools/seed/seed-stand.sh`.

When at least one DB is external, the wizard also asks for
`TENANT_DEFAULT_ID` (UUID in your `persons.insight_tenant_id`) and
whether to seed the external DB (defaults to **No** — pre-marks
`SEEDED_LOCAL_*=true` so `up` leaves your DB alone).

> **`localhost` gotcha.** Inside the container, `localhost` is the
> container itself. Use `host.docker.internal` (Mac/Windows) or your
> LAN IP. The wizard warns when it sees `localhost`.

To switch later: `./dev-compose.sh prune` and re-run the wizard, or
hand-edit `*_EXTERNAL` / `*_HOST` / `*_INTERNAL_PORT` in `.env.compose`
and bounce the stack.

### Frontend modes

| Mode | Wizard does | What runs | Auto-reload? | When |
| --- | --- | --- | --- | --- |
| `ghcr` | `FRONTEND_MODE=ghcr` | published image | no | Backend-only work; save laptop CPU. |
| `dev` | `FRONTEND_MODE=dev` | `pnpm dev` in node:24 against `src/frontend` | Vite HMR | Active FE work. |

A third `built` mode (nginx + host-built dist) is undocumented in the
wizard. To use it, hand-edit `FRONTEND_MODE=built` in `.env.compose`,
`./dev-compose.sh build frontend`, then bounce.

**Switching modes later:** edit `.env.compose` and `down && up
--skip-build`, or override per-run:

```bash
./dev-compose.sh up --frontend-mode=ghcr --skip-build
./dev-compose.sh up --no-frontend                  # backend-only
```

### Local dev auth (Keycloak)

Auth always runs via Keycloak: a real Keycloak container with an actual login
form, exercising the genuine OIDC code path.

The authenticator logs in server-side against the generated
realm's `insight-authenticator` confidential client; the SPA stays cookie/BFF (no
special frontend build), and dev-compose points both the browser and the
authenticator at a host-IP Keycloak issuer so the id_token `iss` validates. See
[`deploy/compose/keycloak/README.md`](deploy/compose/keycloak/README.md) for
login creds, admin console, enforcement, and the custom-claims contract. This is
distinct from [switching the gateway to real
OIDC](#switch-the-gateway-to-real-oidc) below (a production-style toggle against
an external IdP).

### Backend image fallback (ghcr)

Skip the local Rust build for one or more services:

```bash
# Per-run flags (recognised services: analytics, identity-resolution)
./dev-compose.sh up --from-ghcr=analytics,identity-resolution
./dev-compose.sh up --build-only=analytics     # invert: build only this

# Or pin in .env.compose
ANALYTICS_IMAGE=ghcr.io/constructorfabric/insight-analytics:latest
```

The script writes `deploy/compose/override.generated.yml` (gitignored) that
drops the `build:` + bind-mount for the chosen services.

### Watch Rust services

Run a supported Rust service directly from the bind-mounted workspace with
`cargo watch`:

```bash
./dev-compose.sh up --watch=analytics
./dev-compose.sh up --watch=analytics --no-frontend
```

Compose continues to own the service, network, dependencies, auth, and ports.
Cargo registry, git, and target directories use named volumes, so subsequent
debug builds are incremental. A watched service cannot also use `--from-ghcr`
or an image override. Currently supported: `analytics`.

### Settings reference (`.env.compose`)

`.env.compose.example` documents every knob. Blocks:

- **Auto-reload** — `ENABLE_AUTO_RELOAD` (compose-only, never in k8s)
- **Frontend** — `FRONTEND_MODE`, `FRONTEND_IMAGE`
- **Backend image overrides** — `ANALYTICS_IMAGE`, `IDENTITY_RESOLUTION_IMAGE`
- **Host ports** — every published port is configurable
- **Database mode** — `MARIADB_EXTERNAL`/`_HOST`/`_INTERNAL_PORT`/…, ClickHouse equivalents (see [External DBs](#external-mariadb--clickhouse))
- **Credentials** — local-only, kept in dotenv per project policy
- **Seed bookkeeping** — `SEEDED_LOCAL_MARIA`, `SEEDED_LOCAL_CH`
- **Tenant / OIDC** — `TENANT_DEFAULT_ID`, OIDC client info
- **Log level** — `RUST_LOG`

---

## Daily workflow

### Edit code

| Edit | Then | Picked up by |
| --- | --- | --- |
| Watched Rust source | save | cargo-watch rebuild + restart |
| Other Rust source | `./dev-compose.sh build <service>` | watchexec → ~1s restart |
| `deploy/compose/gateway/routes.yaml` (gateway route table) | `docker compose restart gateway` | nginx.conf regenerated at startup |
| `src/backend/services/authenticator/config/*.yaml` | save | watchexec → ~1s restart (bind-mounted) |
| `deploy/compose/analytics-fullauth.yaml` (analytics plugin config) | save | watchexec → ~1s restart (bind-mounted) |
| identity-resolution / analytics env | edit `docker-compose.yml`, `up -d <svc>` | container respawn |
| Frontend (`dev` mode) | save | Vite HMR |
| Frontend (`built` mode) | `./dev-compose.sh build frontend` | nginx auto |
| Frontend (`ghcr` mode) | switch modes | — |

Build targets:

```bash
./dev-compose.sh build analytics            # Rust analytics
./dev-compose.sh build authenticator        # Rust authenticator
./dev-compose.sh build identity-resolution  # Rust identity-resolution
./dev-compose.sh build frontend             # pnpm build → dist/
./dev-compose.sh build rust                 # all Rust services
./dev-compose.sh build all             # everything
./dev-compose.sh up --skip-build       # bounce without rebuilding
```

### Auto-reload mechanic

Each backend container's `ENTRYPOINT` is
`src/backend/docker-entrypoint.sh`:

```text
docker-entrypoint.sh <watched-path> -- <command> [args...]
```

- `ENABLE_AUTO_RELOAD` unset (prod) → `exec`s the command bare.
- `ENABLE_AUTO_RELOAD=true` (set in `.env.compose`) → wraps in
  `watchexec --restart --watch <watched-path>`. Any change to the
  bind-mounted binary triggers SIGTERM + respawn.

**Never set `ENABLE_AUTO_RELOAD` in a k8s manifest** — compose-only.

watchexec watches the parent **directory** (`/app`), not the file —
modern watchexec needs a dir. The image pins the musl static build of
watchexec because bookworm-slim's glibc is older than what stock
watchexec wants, and `useradd -m` ensures `appuser` has a usable
`$HOME` (watchexec dies during config resolution without one).

### Common operations

```bash
# Tail logs
docker compose logs -f gateway authenticator analytics identity-resolution keycloak

# Inspect databases
docker compose exec mariadb mariadb -uinsight -pinsight-local identity
docker compose exec clickhouse clickhouse-client --user insight --password insight-local

# Stop / wipe (escalating)
./dev-compose.sh down                  # stop containers; keep volumes + .env.compose
./dev-compose.sh down --volumes        # also wipe named volumes + deploy/compose/build/
./dev-compose.sh prune                 # interactive nuke — see below

# One-off cargo work
docker compose --profile build run --rm build-rust cargo test -p analytics
```

`prune` is the only command that removes `.env.compose`. Always
interactive — no `--yes` switch. Asks separately whether to also remove
pulled `ghcr.io/constructorfabric/insight-*` images (defaults to no —
they're slow to re-pull). After prune, next `up` re-runs the wizard.

### Live ClickHouse tests

Tests that need a real ClickHouse skip unless a server is named. CI names one;
locally, start a throwaway server and point the suites at it. The suites run on
the host, so besides Docker they need the Rust toolchain the workspace pins
(`rust-version` in `src/backend/Cargo.toml`) and a Python with `pytest`:

```bash
docker run -d --rm --name ch-live -p 18123:8123 \
  -e CLICKHOUSE_USER=insight -e CLICKHOUSE_PASSWORD=insight \
  clickhouse/clickhouse-server:25.8

# Both suites need the database; the sweep also needs the sync-history migration
( set -euo pipefail
  export CLICKHOUSE_URL=http://localhost:18123 CLICKHOUSE_USER=insight CLICKHOUSE_PASSWORD=insight
  source src/ingestion/scripts/lib/ch-exec.sh
  echo "CREATE DATABASE IF NOT EXISTS ingestion_history" | run_ch
  for f in src/ingestion/scripts/migrations/*connector-sync-history*.sql; do run_ch < "$f"; done )

# Connectors (Rust): the live tests are #[ignore]d and apply their own migrations
INTEGRATION_TESTS_CLICKHOUSE_URL=http://localhost:18123 \
INTEGRATION_TESTS_CLICKHOUSE_USER=insight INTEGRATION_TESTS_CLICKHOUSE_PASSWORD=insight \
  cargo test --manifest-path src/backend/Cargo.toml -p connectors -- --ignored

# Reconcile sweep (Python)
SWEEP_TEST_CH_URL=http://localhost:18123 SWEEP_TEST_CH_USER=insight SWEEP_TEST_CH_PASSWORD=insight \
  pytest src/ingestion/reconcile-connectors/tests
```

The sweep reads an empty password as a missing credential, so its server needs
a user with a password, as above.

### Sign in with a real identity provider

Auth is **always on** — there is no bypass. The authenticator signs in only
through the bundled Keycloak broker. Local dev uses a realm generated from the
seed roster. Do not point the authenticator at an upstream identity provider
(Entra, Okta, GitHub, …): its tokens carry no `tenant_id` claim, and the
authenticator refuses them. Register the provider in the broker realm instead:

- **K8s** — add the provider to the tenant in the top-level `tenants` value of
  the env values. The chart renders one realm per tenant, with the tenant
  pin and the `idp_sub` stamp on each provider
  ([deploy/gitops/README.md](deploy/gitops/README.md#keycloak-broker-realms-as-code)).
  The chart refuses to render unless `keycloak.deploy` and
  `keycloakConfig.enabled` are both `true`.
- **Compose** — `AUTHENTICATOR_OIDC_ISSUER` (plus `OIDC_CLIENT_ID` /
  `OIDC_CLIENT_SECRET` and `AUTHENTICATOR_REDIRECT_URI`) in `.env.compose`
  can name another broker realm that stamps `tenant_id`. Leaving them unset
  keeps the default: the bundled Keycloak realm at
  `http://<host-ip>:8085/kc/realms/insight`.

> **Local k8s uses the host `insight.localhost`.** The one tenant of
> `environments/local/values.yaml.template` has the host `insight.localhost`,
> and `keycloak.hostname` is `http://insight.localhost/kc`. Thus the issuer is
> `http://insight.localhost/kc/realms/insight` and the callback is
> `http://insight.localhost/auth/callback`. The `__Host-sid` cookie needs a
> *secure context*. A browser treats `*.localhost` as one and resolves it to
> the loopback address (OrbStack binds the ingress to `localhost:80`). The
> authenticator pod resolves `insight.localhost` to the ingress LoadBalancer
> IP through `authenticator.hostAliases`. The roster personas sign in with the realm password form:
> `make deploy ENV=local` writes them (`make local-login-values`), and their
> password is `INSIGHT_SEED_PERSONA_PASSWORD` (sandbox default `insight-dev`).
> This is **single-machine only**: on a *remote* cluster, your browser's
> `localhost` is your laptop, not the ingress. Remote and shared envs give each
> tenant a real DNS host with TLS (cert-manager), as the `dev` / `virtuozzo`
> overlays do. To examine a remote cluster quickly, run `kubectl port-forward
> svc/insight-gateway 8080:80` and use `http://localhost:8080`.

Keycloak is the issuer in every environment.

---

## Seeding

The seeder lives in [`src/ingestion/tools/seed/`](src/ingestion/tools/seed/):
the `insight_seed` package, its `tests/`, and the artifacts it writes. Its
README documents the layout and the uv / ruff / mypy setup. Both deploy paths
install the package and run the same program (`insight-seed <step>`); only how
it is invoked differs. Generating the compose Keycloak realm also runs from that
package (`insight-seed-realm`, via `uv run`), so `uv` is a prerequisite for
`./dev-compose.sh up`.

**Identity content (after `seed identity`):** CEO, your
`DEV_USER_EMAIL` person (leads the dev team), 4 team leads (dev /
sales / HR / support), 20 ICs (5/team). Visibility is wired through
the BambooHR org-chart source so per-caller `/v1/persons/{email}`
lookups resolve correctly — dev lead sees their 5 reports, CEO sees
the whole tree.

**Silver content (after `seed silver`):** the bronze each vendor would
have delivered, profile-typed per team (`git_*` for devs, `crm_*` for
sales, …), every `src/ingestion/scripts/migrations/*.sql` applied, and
then a dbt build over that bronze — so the staging, silver and
`insight.*` gold relations are the ones the pipeline itself produces,
not rows the seed asserts. The full per-team activity table is in
[`insight_seed/profiles.py`](src/ingestion/tools/seed/insight_seed/profiles.py). analytics's
schema validator flips from "80 metrics error" to "80 ok".

### Compose

`./dev-compose.sh up` auto-seeds on first run after the wizard, then
flips `SEEDED_LOCAL_MARIA` / `SEEDED_LOCAL_CH` to `true` so subsequent
`up`s skip it. Re-seed manually:

```bash
./dev-compose.sh seed            # identity + silver (everything)
./dev-compose.sh seed identity   # MariaDB only
./dev-compose.sh seed silver     # ClickHouse only
```

To force auto-seed on next `up`, clear the `SEEDED_LOCAL_*` markers in
`.env.compose` or `./dev-compose.sh prune`.

### Kubernetes

No auto-seed, but one command. The seeder runs from the `insight-seed`
image the release already pins, so nothing is built or port-forwarded:

```bash
export KUBECONFIG=/path/to/config.yaml
./src/ingestion/tools/seed/seed-stand.sh -n insight --email you@example.com

# Kick analytics so its schema validator re-runs against the
# now-populated silver tables. Without this, schema_status stays
# cached at boot-time 'table_not_found' and the FE shows "no peer
# data" everywhere (cf/insight#1307).
kubectl -n insight rollout restart deploy/insight-analytics
```

The script reads the stand's coordinates from its own ConfigMap and
Secrets — hosts, databases, tenant, image — renders
[`seed-job.yaml.tpl`](src/ingestion/tools/seed/seed-job.yaml.tpl) into a
one-shot Job and follows it. `--dry-run` prints that Job instead of
applying it; `--step identity|silver|analytics` runs one step. No
credential passes through the shell: the Job reads the release's own
`insight-db-creds` by key, as the application MariaDB user.

`--email` must name a user that already exists in the stand's IdP — the
authenticator resolves people by the email claim, so a seeded persona
nobody can authenticate as is not reachable.

Seeding refuses rather than mixing: a tenant already holding `persons`
rows the seeder did not write, or silver tables holding another tenant's
rows (the silver step TRUNCATEs before writing), both stop the run.
`--force` overrides, deliberately.

---

## Dev auth chain (Keycloak)

Auth is **always on** (NGINX_BFF EPIC #1583) — there is no no-auth mode.
Every request that reaches a backend carries an ES256 gateway JWT that
the `gateway` (nginx / OpenResty) injects after the `authenticator`
confirms a valid session. Local dev logs in against the bundled Keycloak
container (realm generated from the seed roster on every `up`), so the
real login code path runs with no external IdP.

```text
1. Browser   → GET /auth/login on the gateway (:8080). The authenticator
               starts an OIDC authorization-code + PKCE flow and 302s to
               Keycloak's /authorize (a real login form).
2. Keycloak  → the user signs in as any seeded persona (password
               `insight-dev`); Keycloak mints a one-time code and 302s
               back to /auth/callback.
3. Gateway   → /auth/callback → authenticator exchanges the code for
               tokens, resolves the person in identity, opens an opaque
               session in Redis, and sets the `__Host-sid` cookie.
               (`__Host-` requires a secure context — HTTPS or
               http://localhost.)
4. Gateway   → on every subsequent /api/* request it runs auth_request
               against the authenticator, mints/attaches the ES256
               gateway JWT, and proxies to analytics /
               identity-resolution + the SPA.
5. Downstream→ analytics and identity-resolution verify the JWT via
               cf-gears-oidc-authn-plugin (JWKS over the authn-tls
               discovery front). Both resolve the caller person from the
               token claims.
```

**Driving it from a real browser (not just curl)** works out of the box — two
things a browser needs that curl doesn't are handled automatically:

- **The callback rides the SPA's own origin** so the `__Host-sid` cookie lands
  where the SPA runs: `AUTHENTICATOR_REDIRECT_URI` defaults to
  `http://localhost:3000/auth/callback` (the Vite origin, which proxies `/auth` +
  `/api` to the gateway) — never the authenticator's own `:8083`, where the
  cookie would strand.
- **The Keycloak issuer is a host IP, not a hostname.** `./dev-compose.sh up`
  auto-detects your host IP and sets `KEYCLOAK_HOSTNAME` +
  `AUTHENTICATOR_OIDC_ISSUER` to `http://<host-ip>:8085/kc/realms/insight`.
  A hostname (`keycloak:8085`) only resolves inside the compose network, and
  `localhost` means the container itself — an IP literal is reachable by the
  browser and by the containers alike, so the id_token `iss` validates on
  both sides of the flow.

So a dev call succeeds when:

- The stack is up with the `keycloak` container (profile `auth-keycloak`,
  started by `up`) and the authenticator
  dev signing key + authn-tls cert exist (generated by `dev-compose.sh up`).
- A row in `persons` has `value_type='email'` and `value_id` matching
  the login email (run `./dev-compose.sh seed identity` — the Keycloak
  realm and the identity seed are generated from the same roster, so
  every realm user resolves to a seeded person).
- The gateway's `routes.yaml` proxies `/api/{prefix}` to the right
  upstream (`deploy/compose/gateway/routes.yaml`).

To drive it from the host with `curl` (or a browser), start at
`http://localhost:8080/auth/login` and follow the redirects with a cookie
jar so the `__Host-sid` cookie is captured (the Keycloak form takes a
seeded email + the `insight-dev` password); subsequent `/api/*` calls
reuse that session. See
[`deploy/compose/keycloak/README.md`](deploy/compose/keycloak/README.md)
for login creds, the admin console, and the custom-claims contract.

---

## Troubleshooting

**`docker compose up` says a bind-mount path doesn't exist.**
You probably skipped the build phase. Re-run `./dev-compose.sh up`
without `--skip-build`, or `./dev-compose.sh build all` first.

**Container exits immediately with "exec format error".**
The bind-mounted binary is the wrong architecture (e.g. host-built on
Apple Silicon, container is linux/amd64). Always build via
`./dev-compose.sh build` — never `cargo build` from the host shell.

**`watchexec: GLIBC_2.39 not found` or `No such file or directory`.**
Image out-of-date (the Dockerfile pins the musl static build of
watchexec and creates a home dir for `appuser`). Force a rebuild:
`docker compose build --no-cache <service>`.

**`authenticator` exits at startup / login fails.**
The authenticator needs its dev ES256 signing key
(`deploy/compose/authenticator-dev-keys/current.pem`) and the analytics
plugin needs the authn-tls discovery cert
(`deploy/compose/authn-tls-certs/`). Both are generated by
`./dev-compose.sh up` (never committed). If they're missing or stale,
re-run `up` (or `prune` then `up`) so the key/cert are regenerated.

**Login returns 403 / "person not found".**
The email you log in with (e.g. `DEV_USER_EMAIL`) must resolve
to a seeded person in identity. Run `./dev-compose.sh seed identity`
first — an unknown person is denied.

**Frontend dev mode hangs at "pnpm install".**
First-run installs all deps into the named volume; can take several
minutes. Subsequent starts are fast. Tail with
`docker compose logs -f insight-front-dev`.

**Port already in use.**
Edit the relevant `*_PORT` in `.env.compose` and `up` again.

**`./dev-compose.sh --start-airbyte` errors out.**
Compose stack doesn't ship Airbyte / Argo. Use the
[Kubernetes path](#kubernetes--interactive).

---

## Code style and reviews

- **Enable the git hooks once** (needs [pre-commit](https://pre-commit.com):
  `pipx install pre-commit` or `brew install pre-commit`), then in the repo:
  `pre-commit install`. Run it again to add the `commit-msg`
  hook to an existing checkout. File checks include Cargo for Rust and Ruff for Python.
  Use `SKIP=<hook-id> git commit` to skip one check.
  The installer leaves your `prepare-commit-msg` hook in place.
- **Check for private references** with a local, case-insensitive extended regular expression.
  From the repository root, set your pattern and install the native Git push hook.

  ```sh
  git config hooks.privateRefPattern '(^|[^[:alnum:]_])(EXAMPLE|SAMPLE)-[0-9]+'
  cp -i scripts/dev/check-commit-refs.sh "$(git rev-parse --git-path hooks/pre-push)"
  ```

  If you already have a pre-push hook, keep it and integrate the script with
  the same arguments and input. Repeat the copy when the script changes.
  Without a pattern both checks are off. Use explicit `github.com` or
  `ssh.github.com` URLs. SSH aliases skip detection.
  The commit check runs when all push URLs point to GitHub. It uses the
  configured editor cleanup mode. Git does not pass command-line `--cleanup`
  overrides to the hook. With an automatic comment character the hook checks
  comments too. The native push hook checks stored messages for every ref
  in a GitHub push. It skips history tracked by remotes whose
  fetch and push URLs all point to GitHub, including private GitHub repositories.
  Use separate remotes for different hosts. Reusing a remote name with a new
  URL can leave old tracking refs that the hook trusts. Fetch upstream before
  pushing to a fork so the hook recognises commits already published there.
- Rust: `cargo fmt` + `cargo clippy --all-targets -- -D warnings`
- Frontend: `pnpm lint` + `pnpm tsc --noEmit`
- Always sign your commits: `git commit -s ...`
- Push to your fork (`origin`), not to `cf` upstream

CI runs the code checks on every PR. The private reference checks run locally.

The weekly release follows [docs/operations/releasing.md](docs/operations/releasing.md).
